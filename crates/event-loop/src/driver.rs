//! The event loop driver: its callbacks, ticks, timers, streams and signals.
//!
//! Upstream: revolt/event-loop src/EventLoop/Driver.php src/EventLoop/Internal/AbstractDriver.php src/EventLoop/Internal/DriverCallback.php src/EventLoop/Internal/DeferCallback.php src/EventLoop/Internal/TimerCallback.php src/EventLoop/Internal/StreamCallback.php src/EventLoop/Internal/StreamReadableCallback.php src/EventLoop/Internal/StreamWritableCallback.php src/EventLoop/Internal/SignalCallback.php src/EventLoop/Driver/StreamSelectDriver.php
//!
//! `AbstractDriver` and `StreamSelectDriver` are one type here: the state
//! lives in a [`Driver`] per thread, and the functions that invoke callbacks
//! borrow it only between invocations, so callbacks can call the
//! [`EventLoop`](crate::EventLoop) facade. Callbacks run in fibers, as
//! upstream ([`fiber`]). Upstream's loop fiber is no fiber here: it is
//! [`run_callback`] and [`invoke_callbacks`]; where it would suspend to
//! `{main}`, they return the interrupt, and [`LoopFiber`] records where to
//! continue on the next run.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use std::{fmt, mem, thread};

use indexmap::{IndexMap, IndexSet};
use php2rs_compatibility_tools::value::{Thrown, Value};

use crate::callback_type::CallbackType;
use crate::driver_factory;
use crate::error::{self, InvalidCallbackError, UNCAUGHT_THROWABLE, UncaughtThrowable};
use crate::fiber::{self, Fiber, FiberId, Yielded};
use crate::fiber_local::FiberLocal;
use crate::timer_queue::TimerQueue;
use crate::tracing_driver::Tracing;

/// What a callback returns: `Ok` when it returns normally, the exception
/// when it throws.
pub type CallbackResult = Result<(), Thrown>;

pub type PlainFn = Box<dyn FnMut(&str) -> CallbackResult>;
pub type SignalFn = Box<dyn FnMut(&str, i32) -> CallbackResult>;
pub type MicrotaskFn = Box<dyn FnOnce() -> CallbackResult>;
pub type HandlerFn = Box<dyn FnMut(Thrown) -> CallbackResult>;

#[cfg(unix)]
pub use unix::{StreamWatch, Watch, descriptor};

/// The closure of a callback, with the stream it watches.
pub enum Closure {
    /// Defer and timer callbacks: `function (string $callbackId)`.
    Plain(PlainFn),
    /// Stream callbacks: `function (string $callbackId, $stream)`.
    #[cfg(unix)]
    Stream(Box<dyn StreamWatch>),
    /// Signal callbacks: `function (string $callbackId, int $signal)`.
    Signal(SignalFn),
}

impl Closure {
    fn call(&mut self, id: &str, signal: i32) -> CallbackResult {
        match self {
            Self::Plain(closure) => closure(id),
            #[cfg(unix)]
            Self::Stream(watch) => watch.call(id),
            Self::Signal(closure) => closure(id, signal),
        }
    }
}

/// What a callback waits for, with its upstream subclass's own properties.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// `DeferCallback`.
    Defer,
    /// `TimerCallback`.
    Timer {
        interval: f64,
        expiration: f64,
        repeat: bool,
    },
    /// `StreamReadableCallback`, by file descriptor.
    Readable(i32),
    /// `StreamWritableCallback`, by file descriptor.
    Writable(i32),
    /// `SignalCallback`.
    Signal(i32),
}

/// `DriverCallback::$enabled` and `$invokable`: a callback is invokable only
/// while it is enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Disabled,
    Enabled,
    Invokable,
}

/// `DriverCallback`.
struct Callback {
    kind: Kind,
    state: State,
    referenced: bool,
    description: String,
    /// `None` while the callback runs or is suspended.
    closure: Option<Closure>,
}

impl Callback {
    const fn callback_type(&self) -> CallbackType {
        match self.kind {
            Kind::Defer => CallbackType::Defer,
            Kind::Timer { repeat: true, .. } => CallbackType::Repeat,
            Kind::Timer { .. } => CallbackType::Delay,
            Kind::Readable(_) => CallbackType::Readable,
            Kind::Writable(_) => CallbackType::Writable,
            Kind::Signal(_) => CallbackType::Signal,
        }
    }

    fn enabled(&self) -> bool {
        self.state != State::Disabled
    }
}

/// A queued microtask (`queue()`).
struct Microtask {
    closure: MicrotaskFn,
    description: String,
}

/// The error handler, with its description for `UncaughtThrowable`.
pub struct ErrorHandler {
    pub(crate) closure: HandlerFn,
    pub(crate) description: String,
}

/// The closure upstream's loop fiber suspends to `{main}` with.
pub enum Interrupt {
    /// `static fn () => throw $exception`.
    Throw(Thrown),
    /// `static fn () => $value`, from `Suspension::resume()`.
    Resume(Value),
}

/// Where upstream's loop fiber is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopFiber {
    /// Not started, or terminated: the next run starts a new one.
    Terminated,
    /// Suspended in `invokeCallbacks()` of the loop body.
    InLoop,
    /// Suspended in `invokeCallbacks()` of a blocking `tick()`, before its
    /// `dispatch()`.
    InTick,
}

/// The code that a suspension suspends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// `{main}`, by generation: a new one starts when the previous one dies.
    Main(u64),
    /// A fiber: a callback, a microtask or an error handler.
    Fiber(FiberId),
}

/// The state of a suspension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuspensionState {
    Idle,
    Pending,
    /// A dead `{main}` suspension: the loop stopped while it was pending.
    Dead,
}

/// The event loop driver: upstream's `StreamSelectDriver` with its
/// `AbstractDriver`. Make one with [`Driver::new`] and install it with
/// [`EventLoop::set_driver`](crate::EventLoop::set_driver); each thread
/// otherwise gets its own on first use.
#[expect(
    clippy::struct_excessive_bools,
    reason = "upstream's $idle and $stopped, and whether the loop fiber runs"
)]
pub struct Driver {
    next_id: String,
    callbacks: IndexMap<String, Callback>,
    enable_queue: IndexSet<String>,
    enable_defer_queue: IndexSet<String>,
    microtask_queue: VecDeque<Microtask>,
    callback_queue: VecDeque<String>,
    /// The suspended signal callbacks whose signal came again.
    missed_signals: IndexSet<String>,
    pub(crate) error_handler: Option<ErrorHandler>,
    /// Counts `setErrorHandler()` calls, so a handler that replaces itself
    /// is not put back.
    pub(crate) error_handler_generation: u64,
    interrupt: Option<Interrupt>,
    idle: bool,
    stopped: bool,
    fiber: LoopFiber,
    /// The loop body runs (upstream: `$this->fiber->isRunning()`).
    executing: bool,
    timer_queue: TimerQueue,
    pub(crate) main_suspension: u64,
    pub(crate) suspensions: HashMap<Target, SuspensionState>,
    /// The fibers that do not run now.
    pub(crate) fibers: HashMap<FiberId, Fiber>,
    /// The code of the fiber that starts now.
    pub(crate) starting: Option<Box<dyn FnOnce(FiberId)>>,
    /// What the fiber that continues now gets from `Fiber::resume()`.
    pub(crate) transfer: Option<Interrupt>,
    /// `\Fiber::getCurrent()`: `None` in `{main}`.
    pub(crate) current_fiber: Option<FiberId>,
    /// `$callbackFiber`: `None` before the first callback, and after a
    /// callback that suspended.
    callback_fiber: Option<FiberId>,
    /// Upstream's `TracingDriver` around this driver.
    pub(crate) traces: Option<Tracing>,
    #[cfg(unix)]
    io: unix::Io,
}

impl Default for Driver {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Driver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Upstream's __debugInfo(): each callback's type and flags.
        let mut map = f.debug_map();
        for (id, callback) in &self.callbacks {
            map.entry(
                id,
                &(
                    callback.callback_type(),
                    callback.enabled(),
                    callback.referenced,
                ),
            );
        }
        map.finish()
    }
}

thread_local! {
    static DRIVER: RefCell<Driver> = {
        // The crate `generator` has its own data for each thread. A thread
        // drops its data in reverse order, and the fibers of the driver need
        // that data while they drop, so it must be there first.
        generator::is_generator();
        RefCell::new(driver_factory::create())
    };
}

/// Runs `f` on this thread's driver. Never called while `f` of another
/// call runs: callbacks are invoked outside it.
pub fn with<R>(f: impl FnOnce(&mut Driver) -> R) -> R {
    DRIVER.with_borrow_mut(f)
}

/// `hrtime(true) / 1_000_000_000`: monotonic seconds.
fn now() -> f64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// `str_increment()` of a callback id: "a", "b", ..., "z", "aa", "ab", ...
fn str_increment(id: &str) -> String {
    let mut bytes = id.as_bytes().to_vec();
    for byte in bytes.iter_mut().rev() {
        if *byte == b'z' {
            *byte = b'a';
        } else {
            *byte += 1;
            return String::from_utf8_lossy(&bytes).into_owned();
        }
    }
    bytes.insert(0, b'a');
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Driver {
    /// A new driver with no callbacks.
    pub fn new() -> Self {
        Self {
            next_id: "a".to_owned(),
            callbacks: IndexMap::new(),
            enable_queue: IndexSet::new(),
            enable_defer_queue: IndexSet::new(),
            microtask_queue: VecDeque::new(),
            callback_queue: VecDeque::new(),
            missed_signals: IndexSet::new(),
            error_handler: None,
            error_handler_generation: 0,
            interrupt: None,
            idle: false,
            stopped: false,
            fiber: LoopFiber::Terminated,
            executing: false,
            timer_queue: TimerQueue::new(),
            main_suspension: 0,
            suspensions: HashMap::new(),
            fibers: HashMap::new(),
            starting: None,
            transfer: None,
            current_fiber: None,
            callback_fiber: None,
            traces: None,
            #[cfg(unix)]
            io: unix::Io::default(),
        }
    }

    fn callback_id(&mut self) -> String {
        let next = str_increment(&self.next_id);
        mem::replace(&mut self.next_id, next)
    }

    /// Registers a callback, enabled and referenced, to be activated in the
    /// next tick.
    pub(crate) fn add(&mut self, kind: Kind, closure: Closure, description: String) -> String {
        let id = self.callback_id();
        self.callbacks.insert(
            id.clone(),
            Callback {
                kind,
                state: State::Enabled,
                referenced: true,
                description,
                closure: Some(closure),
            },
        );
        if kind == Kind::Defer {
            self.enable_defer_queue.insert(id.clone());
        } else {
            self.enable_queue.insert(id.clone());
        }
        id
    }

    /// `queue()`.
    pub(crate) fn queue(&mut self, closure: MicrotaskFn, description: String) {
        self.microtask_queue.push_back(Microtask {
            closure,
            description,
        });
    }

    /// `delay()` and `repeat()`: a timer `interval` seconds from now.
    pub(crate) fn timer(
        &mut self,
        interval: f64,
        repeat: bool,
        closure: PlainFn,
        description: String,
    ) -> Result<String, Thrown> {
        if interval < 0.0 {
            return Err(error::error(if repeat {
                "Interval must be greater than or equal to zero"
            } else {
                "Delay must be greater than or equal to zero"
            }));
        }
        let kind = Kind::Timer {
            interval,
            expiration: now() + interval,
            repeat,
        };
        Ok(self.add(kind, Closure::Plain(closure), description))
    }

    /// `enable()`.
    pub fn enable(&mut self, callback_id: &str) -> Result<String, Thrown> {
        let Some(callback) = self.callbacks.get_mut(callback_id) else {
            return Err(InvalidCallbackError::invalid_identifier(callback_id));
        };
        if callback.enabled() {
            // Callback already enabled.
            return Ok(callback_id.to_owned());
        }
        callback.state = State::Enabled;
        match &mut callback.kind {
            Kind::Defer => {
                self.enable_defer_queue.insert(callback_id.to_owned());
            }
            Kind::Timer {
                interval,
                expiration,
                ..
            } => {
                *expiration = now() + *interval;
                self.enable_queue.insert(callback_id.to_owned());
            }
            _ => {
                self.enable_queue.insert(callback_id.to_owned());
            }
        }
        Ok(callback_id.to_owned())
    }

    /// `disable()`.
    pub fn disable(&mut self, callback_id: &str) -> String {
        let Some(callback) = self.callbacks.get_mut(callback_id) else {
            return callback_id.to_owned();
        };
        if !callback.enabled() {
            // Callback already disabled.
            return callback_id.to_owned();
        }
        callback.state = State::Disabled;
        let kind = callback.kind;
        if kind == Kind::Defer {
            // Callback was only queued to be enabled.
            self.enable_defer_queue.shift_remove(callback_id);
        } else if !self.enable_queue.shift_remove(callback_id) {
            self.deactivate(callback_id, kind);
        }
        callback_id.to_owned()
    }

    /// `cancel()`. Returns the removed callback, to drop it outside the
    /// driver's borrow: its closure may own values with destructors.
    #[must_use]
    pub(crate) fn cancel(&mut self, callback_id: &str) -> Option<impl Sized + use<>> {
        self.disable(callback_id);
        self.missed_signals.shift_remove(callback_id);
        self.callbacks.shift_remove(callback_id)
    }

    /// `reference()`.
    pub fn reference(&mut self, callback_id: &str) -> Result<String, Thrown> {
        let Some(callback) = self.callbacks.get_mut(callback_id) else {
            return Err(InvalidCallbackError::invalid_identifier(callback_id));
        };
        callback.referenced = true;
        Ok(callback_id.to_owned())
    }

    /// `unreference()`.
    pub fn unreference(&mut self, callback_id: &str) -> String {
        if let Some(callback) = self.callbacks.get_mut(callback_id) {
            callback.referenced = false;
        }
        callback_id.to_owned()
    }

    /// `getIdentifiers()`.
    pub fn get_identifiers(&self) -> Vec<String> {
        self.callbacks.keys().cloned().collect()
    }

    fn get(&self, callback_id: &str) -> Result<&Callback, Thrown> {
        self.callbacks
            .get(callback_id)
            .ok_or_else(|| InvalidCallbackError::invalid_identifier(callback_id))
    }

    /// `getType()`.
    pub fn get_type(&self, callback_id: &str) -> Result<CallbackType, Thrown> {
        self.get(callback_id).map(Callback::callback_type)
    }

    /// `isEnabled()`.
    pub fn is_enabled(&self, callback_id: &str) -> Result<bool, Thrown> {
        self.get(callback_id).map(Callback::enabled)
    }

    /// `isReferenced()`.
    pub fn is_referenced(&self, callback_id: &str) -> Result<bool, Thrown> {
        self.get(callback_id).map(|callback| callback.referenced)
    }

    /// `stop()`.
    pub const fn stop(&mut self) {
        self.stopped = true;
    }

    /// `isRunning()`: the loop runs, or a `{main}` suspension interrupted it.
    pub fn is_running(&self) -> bool {
        self.fiber != LoopFiber::Terminated
    }

    /// The loop body runs: a callback is executing now.
    pub(crate) const fn executing(&self) -> bool {
        self.executing
    }

    /// A terminated fiber has no suspension: a resume of it is an error.
    pub(crate) fn forget_suspension(&mut self, fiber: FiberId) {
        self.suspensions.remove(&Target::Fiber(fiber));
    }

    pub(crate) fn set_interrupt(&mut self, interrupt: Interrupt) {
        self.interrupt = Some(interrupt);
    }

    fn enqueue_callback(&mut self, callback_id: &str) {
        self.callback_queue.push_back(callback_id.to_owned());
        self.idle = false;
    }

    fn is_empty(&self) -> bool {
        !self
            .callbacks
            .values()
            .any(|callback| callback.enabled() && callback.referenced)
    }

    /// The first half of `tick()`: activates the enabled callbacks and
    /// queues the deferred ones. Returns whether the tick blocks.
    fn tick_start(&mut self, previous_idle: bool) -> Result<bool, Thrown> {
        let enabled: Vec<String> = self.enable_queue.iter().cloned().collect();
        self.activate(&enabled)?;
        for id in &enabled {
            if let Some(callback) = self.callbacks.get_mut(id) {
                callback.state = State::Invokable;
            }
        }
        self.enable_queue.clear();
        for id in mem::take(&mut self.enable_defer_queue) {
            if let Some(callback) = self.callbacks.get_mut(&id) {
                callback.state = State::Invokable;
            }
            self.enqueue_callback(&id);
        }
        Ok(previous_idle && !self.stopped && !self.is_empty())
    }

    /// The second half of `tick()`: `dispatch()`, blocking only if the
    /// callbacks of the first half enabled nothing.
    fn tick_finish(&mut self, blocking: bool) -> Result<(), Thrown> {
        let blocking =
            blocking && self.enable_defer_queue.is_empty() && self.enable_queue.is_empty();
        self.dispatch(blocking)
    }

    /// `StreamSelectDriver::activate()`.
    fn activate(&mut self, ids: &[String]) -> Result<(), Thrown> {
        for id in ids {
            let Some(callback) = self.callbacks.get(id) else {
                continue;
            };
            match callback.kind {
                Kind::Defer => {}
                Kind::Timer { expiration, .. } => self.timer_queue.insert(id, expiration),
                #[cfg(unix)]
                Kind::Readable(_) | Kind::Writable(_) | Kind::Signal(_) => {
                    self.io.activate(id, callback.kind)?;
                }
                #[cfg(not(unix))]
                Kind::Readable(_) | Kind::Writable(_) | Kind::Signal(_) => {}
            }
        }
        Ok(())
    }

    /// `StreamSelectDriver::deactivate()`.
    fn deactivate(&mut self, id: &str, kind: Kind) {
        match kind {
            Kind::Defer => {}
            Kind::Timer { .. } => self.timer_queue.remove(id),
            #[cfg(unix)]
            Kind::Readable(_) | Kind::Writable(_) | Kind::Signal(_) => self.io.deactivate(id, kind),
            #[cfg(not(unix))]
            Kind::Readable(_) | Kind::Writable(_) | Kind::Signal(_) => {}
        }
    }

    /// `StreamSelectDriver::dispatch()`.
    fn dispatch(&mut self, mut blocking: bool) -> Result<(), Thrown> {
        #[cfg(unix)]
        {
            for signal in self.io.pending_signals() {
                for id in self.io.signal_callbacks(signal) {
                    self.enqueue_callback(&id);
                }
                blocking = false;
            }
        }
        let timeout = if blocking { self.get_timeout() } else { 0.0 };
        self.select_streams(timeout)?;
        let now = now();
        while let Some((id, _)) = self.timer_queue.extract(now) {
            self.enqueue_callback(&id);
        }
        Ok(())
    }

    /// `StreamSelectDriver::getTimeout()`: seconds until the next timer,
    /// or -1 without timers.
    fn get_timeout(&self) -> f64 {
        let Some(expiration) = self.timer_queue.peek() else {
            return -1.0;
        };
        let expiration = expiration - now();
        if expiration > 0.0 { expiration } else { 0.0 }
    }

    /// `StreamSelectDriver::selectStreams()`, on `poll(2)`.
    fn select_streams(&mut self, timeout: f64) -> Result<(), Thrown> {
        #[cfg(unix)]
        if self.io.has_descriptors() {
            let (readable, writable) = self.io.poll(&self.callbacks, timeout)?;
            for id in readable.iter().chain(&writable) {
                self.enqueue_callback(id);
            }
            return Ok(());
        }
        if timeout < 0.0 {
            // Only signal callbacks are enabled, so sleep indefinitely.
            thread::sleep(Duration::MAX);
        } else if timeout > 0.0 {
            // Sleep until next timer expires.
            thread::sleep(Duration::try_from_secs_f64(timeout).unwrap_or(Duration::MAX));
        }
        Ok(())
    }

    /// Takes the next invokable callback off the queue, the way upstream's
    /// callback fiber does before it invokes it: a defer or a one-off timer
    /// is cancelled, a repeating timer re-enabled.
    fn next_callback(&mut self) -> Option<Prepared> {
        while let Some(id) = self.callback_queue.pop_front() {
            let Some(callback) = self.callbacks.get(&id) else {
                continue;
            };
            if callback.state != State::Invokable {
                continue;
            }
            let kind = callback.kind;
            let signal = if let Kind::Signal(signal) = kind {
                signal
            } else {
                0
            };
            if callback.closure.is_none() {
                // The callback is suspended, and its closure with it.
                if signal != 0 {
                    self.missed_signals.insert(id);
                }
                continue;
            }
            let (closure, description, owned) = match kind {
                Kind::Defer | Kind::Timer { repeat: false, .. } => {
                    self.disable(&id);
                    let Some(callback) = self.callbacks.shift_remove(&id) else {
                        continue;
                    };
                    if let Some(traces) = &mut self.traces {
                        traces.cancelled(&id, None);
                    }
                    (callback.closure, callback.description, true)
                }
                _ => {
                    if let Kind::Timer { .. } = kind {
                        // Disable and re-enable, so it's not executed repeatedly in the same tick.
                        // See https://github.com/amphp/amp/issues/131
                        self.disable(&id);
                        let _ = self.enable(&id);
                    }
                    let Some(callback) = self.callbacks.get_mut(&id) else {
                        continue;
                    };
                    (callback.closure.take(), callback.description.clone(), false)
                }
            };
            let Some(closure) = closure else {
                continue;
            };
            return Some(Prepared {
                id,
                closure,
                description,
                signal,
                owned,
            });
        }
        None
    }

    /// Gives a callback its closure back after it ran, unless it was
    /// cancelled meanwhile; then the closure is returned, to drop outside
    /// the driver's borrow.
    fn restore(&mut self, id: &str, closure: Closure) -> Option<Closure> {
        match self.callbacks.get_mut(id) {
            Some(callback) if callback.closure.is_none() => {
                callback.closure = Some(closure);
                if self.missed_signals.shift_remove(id) {
                    self.enqueue_callback(id);
                }
                None
            }
            _ => Some(closure),
        }
    }
}

/// A callback taken off the queue, ready to run.
struct Prepared {
    id: String,
    closure: Closure,
    description: String,
    signal: i32,
    /// The callback was cancelled before it runs: its closure is dropped after.
    owned: bool,
}

/// `AbstractDriver::error()`: hands the exception to the error handler, or
/// makes the loop throw it.
fn error(description: &str, exception: Thrown) {
    let handler = with(|driver| {
        driver
            .error_handler
            .take()
            .map(|handler| (handler, driver.error_handler_generation))
    });
    let Some((handler, generation)) = handler else {
        // Explicitly override the previous interrupt if it exists in this case, hiding the exception is worse.
        let exception = if exception.class == UNCAUGHT_THROWABLE {
            exception
        } else {
            UncaughtThrowable::throwing_callback(description, exception)
        };
        with(|driver| driver.set_interrupt(Interrupt::Throw(exception)));
        return;
    };
    // The handler has its own fiber, so it can suspend.
    let fiber = fiber::create(move |_| error_callback(handler, generation, exception));
    fiber::run(fiber, None);
}

/// Upstream's `$errorCallback`: the body of the fiber of an error handler.
fn error_callback(mut handler: ErrorHandler, generation: u64, exception: Thrown) {
    let result = (handler.closure)(exception);
    let description = handler.description.clone();
    let replaced = with(|driver| {
        if driver.error_handler_generation == generation {
            driver.error_handler = Some(handler);
            None
        } else {
            Some(handler)
        }
    });
    drop(replaced);
    if let Err(exception) = result {
        let exception = if exception.class == UNCAUGHT_THROWABLE {
            exception
        } else {
            UncaughtThrowable::throwing_error_handler(&description, exception)
        };
        with(|driver| driver.set_interrupt(Interrupt::Throw(exception)));
    }
}

fn interrupted() -> bool {
    with(|driver| driver.interrupt.is_some())
}

/// Whether `fiber` runs the callbacks. When a callback suspends, a new
/// fiber takes its place, and the old one ends after its callback.
fn is_callback_fiber(fiber: FiberId) -> bool {
    with(|driver| driver.callback_fiber == Some(fiber))
}

/// `invokeMicrotasks()`: `false` when `fiber` must end.
fn invoke_microtasks(fiber: FiberId) -> bool {
    while let Some(task) = with(|driver| driver.microtask_queue.pop_front()) {
        if let Err(exception) = (task.closure)() {
            error(&task.description, exception);
        }
        FiberLocal::clear();
        if !is_callback_fiber(fiber) {
            return false;
        }
        if interrupted() {
            fiber::suspend(Yielded::Marker);
        }
    }
    true
}

/// The body of upstream's callback fiber: runs microtasks and queued
/// callbacks, and suspends when an interrupt is set or both queues are
/// empty.
fn callback_fiber(fiber: FiberId) {
    loop {
        if !invoke_microtasks(fiber) {
            return;
        }
        while let Some(prepared) = with(Driver::next_callback) {
            invoke(prepared);
            if !is_callback_fiber(fiber) {
                return;
            }
            if interrupted() {
                fiber::suspend(Yielded::Marker);
            }
            if !invoke_microtasks(fiber) {
                return;
            }
        }
        fiber::suspend(Yielded::Marker);
    }
}

/// Runs one callback.
fn invoke(prepared: Prepared) {
    let Prepared {
        id,
        mut closure,
        description,
        signal,
        owned,
    } = prepared;
    let result = closure.call(&id, signal);
    let leftover = if owned {
        Some(closure)
    } else {
        with(|driver| driver.restore(&id, closure))
    };
    if let Err(exception) = result {
        error(&description, exception);
    }
    FiberLocal::clear();
    drop(leftover);
}

/// `invokeCallbacks()`: returns the interrupt the loop fiber would suspend
/// to `{main}` with.
fn invoke_callbacks() -> Option<Interrupt> {
    loop {
        let queued =
            with(|driver| !driver.microtask_queue.is_empty() || !driver.callback_queue.is_empty());
        if !queued {
            return None;
        }
        let fiber = with(|driver| driver.callback_fiber).unwrap_or_else(|| {
            let fiber = fiber::create(callback_fiber);
            with(|driver| driver.callback_fiber = Some(fiber));
            fiber
        });
        if fiber::run(fiber, None) != Yielded::Marker {
            // createCallbackFiber()
            with(|driver| driver.callback_fiber = None);
        }
        if let Some(interrupt) = with(|driver| driver.interrupt.take()) {
            return Some(interrupt);
        }
    }
}

/// What the loop body does next.
enum Step {
    Return,
    Interrupt(Interrupt),
    Tick(bool),
}

/// The body of upstream's loop fiber, started or resumed.
fn loop_fiber() -> Result<Option<Interrupt>, Thrown> {
    let resumed = with(|driver| {
        let resumed = driver.fiber;
        if resumed == LoopFiber::Terminated {
            driver.stopped = false;
            driver.fiber = LoopFiber::InLoop;
        }
        resumed
    });
    // Invoke microtasks if we have some.
    if let Some(interrupt) = invoke_callbacks() {
        return Ok(Some(interrupt));
    }
    if resumed == LoopFiber::InTick {
        with(|driver| {
            driver.fiber = LoopFiber::InLoop;
            driver.tick_finish(true)
        })?;
        if let Some(interrupt) = invoke_callbacks() {
            return Ok(Some(interrupt));
        }
    }
    loop {
        let step = with(|driver| -> Result<Step, Thrown> {
            if driver.stopped {
                return Ok(Step::Return);
            }
            if let Some(interrupt) = driver.interrupt.take() {
                return Ok(Step::Interrupt(interrupt));
            }
            if driver.is_empty() {
                return Ok(Step::Return);
            }
            let previous_idle = driver.idle;
            driver.idle = true;
            driver.tick_start(previous_idle).map(Step::Tick)
        })?;
        match step {
            Step::Return => {
                with(|driver| driver.fiber = LoopFiber::Terminated);
                return Ok(None);
            }
            Step::Interrupt(interrupt) => return Ok(Some(interrupt)),
            Step::Tick(blocking) => {
                if blocking {
                    with(|driver| driver.fiber = LoopFiber::InTick);
                    if let Some(interrupt) = invoke_callbacks() {
                        return Ok(Some(interrupt));
                    }
                }
                with(|driver| {
                    driver.fiber = LoopFiber::InLoop;
                    driver.tick_finish(blocking)
                })?;
                if let Some(interrupt) = invoke_callbacks() {
                    return Ok(Some(interrupt));
                }
            }
        }
    }
}

/// `$this->runCallback`: starts or resumes the loop fiber until it returns
/// or suspends to `{main}`. An exception out of the loop body terminates it.
pub fn run_callback() -> Result<Option<Interrupt>, Thrown> {
    with(|driver| driver.executing = true);
    let result = loop_fiber();
    with(|driver| {
        driver.executing = false;
        if result.is_err() {
            driver.fiber = LoopFiber::Terminated;
        }
    });
    result
}

#[cfg(unix)]
mod unix {
    //! The streams and signals of `StreamSelectDriver`, on `poll(2)` and
    //! signal-hook's self-pipe instead of `stream_select()` and pcntl.

    use std::collections::HashMap;
    use std::io::{self, Read};
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{LazyLock, Mutex};

    use indexmap::{IndexMap, IndexSet};
    use php2rs_compatibility_tools::value::Thrown;
    use rustix::event::{self, PollFd, PollFlags, Timespec};
    use rustix::io::Errno;
    use signal_hook::{SigId, flag, low_level};

    use super::{Callback, CallbackResult, Closure, Kind};
    use crate::error::UnsupportedFeatureException;

    /// A stream with its callback's closure.
    pub trait StreamWatch {
        fn fd(&self) -> BorrowedFd<'_>;
        fn call(&mut self, id: &str) -> CallbackResult;
    }

    /// The stream a callback watches, owned by the loop until the callback
    /// is cancelled, with the closure it is passed to.
    pub struct Watch<S, F> {
        pub(crate) stream: S,
        pub(crate) closure: F,
    }

    impl<S: AsFd, F: FnMut(&str, &S) -> CallbackResult> StreamWatch for Watch<S, F> {
        fn fd(&self) -> BorrowedFd<'_> {
            self.stream.as_fd()
        }

        fn call(&mut self, id: &str) -> CallbackResult {
            (self.closure)(id, &self.stream)
        }
    }

    /// The file descriptor of a stream, the key upstream gets from
    /// `(int) $stream`.
    pub fn descriptor(stream: &impl AsFd) -> i32 {
        stream.as_fd().as_raw_fd()
    }

    /// A signal's self-pipe: signal-hook writes a byte for each delivery.
    struct SignalPipe {
        reader: UnixStream,
        id: SigId,
    }

    #[derive(Default)]
    pub(super) struct Io {
        read_callbacks: IndexMap<i32, IndexSet<String>>,
        write_callbacks: IndexMap<i32, IndexSet<String>>,
        signal_callbacks: IndexMap<i32, IndexSet<String>>,
        signal_pipes: IndexMap<i32, SignalPipe>,
    }

    impl Io {
        pub(super) fn activate(&mut self, id: &str, kind: Kind) -> Result<(), Thrown> {
            match kind {
                Kind::Readable(fd) => {
                    self.read_callbacks
                        .entry(fd)
                        .or_default()
                        .insert(id.to_owned());
                }
                Kind::Writable(fd) => {
                    self.write_callbacks
                        .entry(fd)
                        .or_default()
                        .insert(id.to_owned());
                }
                Kind::Signal(signal) => {
                    if !self.signal_callbacks.contains_key(&signal) {
                        let pipe = register(signal)?;
                        self.signal_pipes.insert(signal, pipe);
                    }
                    self.signal_callbacks
                        .entry(signal)
                        .or_default()
                        .insert(id.to_owned());
                }
                Kind::Defer | Kind::Timer { .. } => {}
            }
            Ok(())
        }

        pub(super) fn deactivate(&mut self, id: &str, kind: Kind) {
            match kind {
                Kind::Readable(fd) => remove(&mut self.read_callbacks, fd, id),
                Kind::Writable(fd) => remove(&mut self.write_callbacks, fd, id),
                Kind::Signal(signal) => {
                    remove(&mut self.signal_callbacks, signal, id);
                    if !self.signal_callbacks.contains_key(&signal)
                        && let Some(pipe) = self.signal_pipes.shift_remove(&signal)
                    {
                        unregister(signal, &pipe);
                    }
                }
                Kind::Defer | Kind::Timer { .. } => {}
            }
        }

        /// `pcntl_signal_dispatch()`: the signals delivered since the last
        /// call, in the order their callbacks were first activated.
        pub(super) fn pending_signals(&self) -> Vec<i32> {
            let mut signals = Vec::new();
            for (&signal, pipe) in &self.signal_pipes {
                let mut buffer = [0_u8; 64];
                let mut delivered = false;
                loop {
                    match (&pipe.reader).read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => delivered = true,
                    }
                }
                if delivered {
                    signals.push(signal);
                }
            }
            signals
        }

        pub(super) fn signal_callbacks(&self, signal: i32) -> Vec<String> {
            self.signal_callbacks
                .get(&signal)
                .map_or_else(Vec::new, |ids| ids.iter().cloned().collect())
        }

        pub(super) fn has_descriptors(&self) -> bool {
            !self.read_callbacks.is_empty()
                || !self.write_callbacks.is_empty()
                || !self.signal_pipes.is_empty()
        }

        /// `stream_select()` on `poll(2)`: returns the callbacks of the
        /// readable streams, then of the writable ones, in upstream's order.
        /// A signal during the wait returns nothing, as `stream_select()`
        /// interrupted by a signal (EINTR) does.
        pub(super) fn poll(
            &self,
            callbacks: &IndexMap<String, Callback>,
            timeout: f64,
        ) -> Result<(Vec<String>, Vec<String>), Thrown> {
            let mut descriptors: IndexMap<i32, (BorrowedFd<'_>, PollFlags)> = IndexMap::new();
            for (watched, flags) in [
                (&self.read_callbacks, PollFlags::IN),
                (&self.write_callbacks, PollFlags::OUT),
            ] {
                for (&fd, ids) in watched {
                    let Some(borrowed) = ids.iter().find_map(|id| stream_fd(callbacks, id)) else {
                        continue;
                    };
                    descriptors
                        .entry(fd)
                        .or_insert((borrowed, PollFlags::empty()))
                        .1 |= flags;
                }
            }
            let streams = descriptors.len();
            let mut fds: Vec<PollFd<'_>> = descriptors
                .values()
                .map(|&(fd, flags)| PollFd::from_borrowed_fd(fd, flags))
                .chain(
                    self.signal_pipes
                        .values()
                        .map(|pipe| PollFd::new(&pipe.reader, PollFlags::IN)),
                )
                .collect();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "upstream passes (int) $timeout seconds and microseconds"
            )]
            let timeout = (timeout >= 0.0).then(|| {
                // `(int) $timeout` seconds and microseconds, as upstream passes them.
                let seconds = timeout.trunc();
                let microseconds = ((timeout - seconds) * 1_000_000.0) as i64;
                Timespec {
                    tv_sec: (seconds as i64).min(i64::from(i32::MAX)),
                    tv_nsec: microseconds * 1000,
                }
            });
            match event::poll(&mut fds, timeout.as_ref()) {
                Ok(0) | Err(Errno::INTR) => return Ok((Vec::new(), Vec::new())),
                Ok(_) => {}
                Err(errno) => {
                    return Err(Thrown::new(
                        "Exception",
                        format!(
                            "Unknown error during stream_select: {}",
                            io::Error::from(errno)
                        ),
                        0,
                    ));
                }
            }
            if fds[streams..].iter().any(|fd| !fd.revents().is_empty()) {
                return Ok((Vec::new(), Vec::new()));
            }
            let ready: IndexMap<i32, PollFlags> = descriptors
                .keys()
                .zip(&fds)
                .map(|(&fd, polled)| (fd, polled.revents()))
                .collect();
            let readable = ready_callbacks(
                &self.read_callbacks,
                &ready,
                PollFlags::IN | PollFlags::HUP | PollFlags::ERR,
            );
            let writable = ready_callbacks(
                &self.write_callbacks,
                &ready,
                PollFlags::OUT | PollFlags::HUP | PollFlags::ERR,
            );
            Ok((readable, writable))
        }
    }

    impl Drop for Io {
        /// `StreamSelectDriver::__destruct()`: the signal handlers go.
        fn drop(&mut self) {
            for (signal, pipe) in self.signal_pipes.drain(..) {
                unregister(signal, &pipe);
            }
        }
    }

    fn stream_fd<'a>(
        callbacks: &'a IndexMap<String, Callback>,
        id: &str,
    ) -> Option<BorrowedFd<'a>> {
        match callbacks.get(id)?.closure.as_ref()? {
            Closure::Stream(watch) => Some(watch.fd()),
            Closure::Plain(_) | Closure::Signal(_) => None,
        }
    }

    fn ready_callbacks(
        watched: &IndexMap<i32, IndexSet<String>>,
        ready: &IndexMap<i32, PollFlags>,
        flags: PollFlags,
    ) -> Vec<String> {
        watched
            .iter()
            .filter(|(fd, _)| {
                ready
                    .get(*fd)
                    .is_some_and(|revents| revents.intersects(flags))
            })
            .flat_map(|(_, ids)| ids.iter().cloned())
            .collect()
    }

    fn remove(map: &mut IndexMap<i32, IndexSet<String>>, key: i32, id: &str) {
        if let Some(ids) = map.get_mut(&key) {
            ids.shift_remove(id);
            if ids.is_empty() {
                map.shift_remove(&key);
            }
        }
    }

    /// `pcntl_signal($signal, $handler)`, as a self-pipe.
    fn register(signal: i32) -> Result<SignalPipe, Thrown> {
        let failed = |error: &io::Error| {
            UnsupportedFeatureException::with_message(format!(
                "Failed to register signal handler; Errno: {}; {error}",
                error.raw_os_error().unwrap_or(0)
            ))
        };
        let (reader, writer) = UnixStream::pair().map_err(|error| failed(&error))?;
        reader
            .set_nonblocking(true)
            .map_err(|error| failed(&error))?;
        writer
            .set_nonblocking(true)
            .map_err(|error| failed(&error))?;
        let id = low_level::pipe::register(signal, writer).map_err(|error| failed(&error))?;
        default_action(signal, |waiting| waiting + 1);
        Ok(SignalPipe { reader, id })
    }

    /// `pcntl_signal($signal, \SIG_DFL)`, when no other thread's loop waits
    /// for the signal.
    fn unregister(signal: i32, pipe: &SignalPipe) {
        low_level::unregister(pipe.id);
        default_action(signal, |waiting| waiting.saturating_sub(1));
    }

    /// Counts the loops that wait for a signal. signal-hook keeps its handler
    /// installed, so the handler does the signal's default action itself
    /// while no loop waits for it.
    fn default_action(signal: i32, count: impl FnOnce(usize) -> usize) {
        static WAITING: LazyLock<Mutex<HashMap<i32, (usize, &AtomicBool)>>> =
            LazyLock::new(Mutex::default);
        // Nothing panics while the lock is held, so it is never poisoned.
        let Ok(mut signals) = WAITING.lock() else {
            return;
        };
        let (waiting, enabled) = signals.entry(signal).or_insert_with(|| {
            // One flag for each signal number, for the whole program.
            let enabled: &AtomicBool = Box::leak(Box::default());
            // Fails for a real-time signal, which then stays ignored.
            let _ = flag::register_conditional_default(signal, enabled);
            (0, enabled)
        });
        *waiting = count(*waiting);
        enabled.store(*waiting == 0, Ordering::SeqCst);
    }
}
