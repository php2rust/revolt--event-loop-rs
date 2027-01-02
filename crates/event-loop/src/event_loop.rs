//! The static facade of the event loop.
//!
//! Upstream: revolt/event-loop src/EventLoop.php

use std::mem;
#[cfg(unix)]
use std::os::fd::AsFd;
use std::panic::Location;

use php2rs_compatibility_tools::value::Thrown;

use crate::callback_type::CallbackType;
use crate::driver::{self, CallbackResult, Closure, Driver, ErrorHandler, Interrupt, Kind};
use crate::error::{self, describe_closure};
use crate::suspension::Suspension;
use crate::tracing_driver::Tracing;

/// `Revolt\EventLoop`: the event loop of the current thread.
///
/// Every thread has its own driver, made on first use (upstream's
/// `DriverFactory` picks `StreamSelectDriver` without extensions; this port
/// has that one driver, which [`TracingDriver`](crate::TracingDriver) can
/// wrap).
#[derive(Debug)]
pub struct EventLoop;

impl EventLoop {
    /// `setDriver()`: replaces this thread's driver.
    pub fn set_driver(driver: impl Into<Driver>) -> Result<(), Thrown> {
        let driver = driver.into();
        let previous = driver::with(|current| {
            if current.is_running() {
                return Err(error::error(
                    "Can't swap the event loop driver while the driver is running",
                ));
            }
            Ok(mem::replace(current, driver))
        })?;
        drop(previous);
        Ok(())
    }

    /// `queue()`: runs `closure` as a microtask, before the next callback.
    #[track_caller]
    pub fn queue<F: FnOnce() -> CallbackResult + 'static>(closure: F) {
        let location = Location::caller();
        let description = describe_closure::<F>(location);
        driver::with(|driver| driver.queue(Box::new(closure), description));
    }

    /// `defer()`: runs `closure` in the next tick.
    #[track_caller]
    pub fn defer<F: FnMut(&str) -> CallbackResult + 'static>(closure: F) -> String {
        let location = Location::caller();
        let description = describe_closure::<F>(location);
        driver::with(|driver| {
            let id = driver.add(Kind::Defer, Closure::Plain(Box::new(closure)), description);
            Self::created(driver, &id, "defer", location);
            id
        })
    }

    /// `delay()`: runs `closure` once, `delay` seconds from now.
    #[track_caller]
    pub fn delay<F: FnMut(&str) -> CallbackResult + 'static>(
        delay: f64,
        closure: F,
    ) -> Result<String, Thrown> {
        let location = Location::caller();
        let description = describe_closure::<F>(location);
        driver::with(|driver| {
            let id = driver.timer(delay, false, Box::new(closure), description)?;
            Self::created(driver, &id, "delay", location);
            Ok(id)
        })
    }

    /// `repeat()`: runs `closure` every `interval` seconds.
    #[track_caller]
    pub fn repeat<F: FnMut(&str) -> CallbackResult + 'static>(
        interval: f64,
        closure: F,
    ) -> Result<String, Thrown> {
        let location = Location::caller();
        let description = describe_closure::<F>(location);
        driver::with(|driver| {
            let id = driver.timer(interval, true, Box::new(closure), description)?;
            Self::created(driver, &id, "repeat", location);
            Ok(id)
        })
    }

    /// `onReadable()`: runs `closure` whenever `stream` is readable. The loop
    /// owns the stream until the callback is cancelled.
    #[cfg(unix)]
    #[track_caller]
    pub fn on_readable<S, F>(stream: S, closure: F) -> String
    where
        S: AsFd + 'static,
        F: FnMut(&str, &S) -> CallbackResult + 'static,
    {
        Self::on_stream(
            stream,
            closure,
            Kind::Readable,
            "on_readable",
            Location::caller(),
        )
    }

    /// `onWritable()`: runs `closure` whenever `stream` is writable. The loop
    /// owns the stream until the callback is cancelled.
    #[cfg(unix)]
    #[track_caller]
    pub fn on_writable<S, F>(stream: S, closure: F) -> String
    where
        S: AsFd + 'static,
        F: FnMut(&str, &S) -> CallbackResult + 'static,
    {
        Self::on_stream(
            stream,
            closure,
            Kind::Writable,
            "on_writable",
            Location::caller(),
        )
    }

    #[cfg(unix)]
    fn on_stream<S, F>(
        stream: S,
        closure: F,
        kind: fn(i32) -> Kind,
        method: &'static str,
        location: &'static Location<'static>,
    ) -> String
    where
        S: AsFd + 'static,
        F: FnMut(&str, &S) -> CallbackResult + 'static,
    {
        let description = describe_closure::<F>(location);
        let kind = kind(driver::descriptor(&stream));
        let watch = driver::Watch { stream, closure };
        driver::with(|driver| {
            let id = driver.add(kind, Closure::Stream(Box::new(watch)), description);
            Self::created(driver, &id, method, location);
            id
        })
    }

    /// `onSignal()`: runs `closure` whenever the process receives `signal`.
    /// The handler is installed when the callback is first activated: an
    /// unsupported signal makes that tick throw.
    #[track_caller]
    pub fn on_signal<F: FnMut(&str, i32) -> CallbackResult + 'static>(
        signal: i32,
        closure: F,
    ) -> Result<String, Thrown> {
        if !cfg!(unix) {
            return Err(crate::UnsupportedFeatureException::with_message(
                "Signal handling requires the pcntl extension",
            ));
        }
        let location = Location::caller();
        let description = describe_closure::<F>(location);
        Ok(driver::with(|driver| {
            let closure = Closure::Signal(Box::new(closure));
            let id = driver.add(Kind::Signal(signal), closure, description);
            Self::created(driver, &id, "on_signal", location);
            id
        }))
    }

    /// Records the creation trace of a callback in a tracing driver.
    fn created(
        driver: &mut Driver,
        callback_id: &str,
        method: &'static str,
        location: &'static Location<'static>,
    ) {
        if let Some(traces) = &mut driver.traces {
            traces.created(callback_id, method, location);
        }
    }

    /// Records a successful call in a tracing driver, or adds the traces of
    /// the callback to the error.
    fn traced(
        driver: &mut Driver,
        callback_id: &str,
        result: Result<String, Thrown>,
        record: fn(&mut Tracing, &str),
    ) -> Result<String, Thrown> {
        let Some(traces) = &mut driver.traces else {
            return result;
        };
        match result {
            Ok(id) => {
                record(traces, callback_id);
                Ok(id)
            }
            Err(error) => Err(traces.add_info(callback_id, error)),
        }
    }

    /// `enable()`: makes a disabled callback active again, from the next tick.
    /// Returns the identifier.
    ///
    /// # Errors
    ///
    /// An `InvalidCallbackError` for an unknown identifier.
    pub fn enable(callback_id: &str) -> Result<String, Thrown> {
        driver::with(|driver| {
            let result = driver.enable(callback_id);
            Self::traced(driver, callback_id, result, Tracing::enabled)
        })
    }

    /// `disable()`: the callback does not run until [`EventLoop::enable`]. It
    /// keeps its identifier and its memory: cancel a callback that is no longer
    /// necessary. An unknown identifier is ignored. Returns the identifier.
    pub fn disable(callback_id: &str) -> String {
        driver::with(|driver| {
            if let Some(traces) = &mut driver.traces {
                traces.disabled(callback_id);
            }
            driver.disable(callback_id)
        })
    }

    /// `cancel()`: removes the callback. Its identifier is not valid after this.
    /// An unknown identifier is ignored.
    #[track_caller]
    pub fn cancel(callback_id: &str) {
        let location = Location::caller();
        let removed = driver::with(|driver| {
            let removed = driver.cancel(callback_id);
            if let Some(traces) = &mut driver.traces {
                traces.cancelled(callback_id, Some(location));
            }
            removed
        });
        drop(removed);
    }

    /// `reference()`: the callback keeps the loop running while it is enabled,
    /// which is the default. Returns the identifier.
    ///
    /// # Errors
    ///
    /// An `InvalidCallbackError` for an unknown identifier.
    pub fn reference(callback_id: &str) -> Result<String, Thrown> {
        driver::with(|driver| {
            let result = driver.reference(callback_id);
            Self::traced(driver, callback_id, result, Tracing::referenced)
        })
    }

    /// `unreference()`: the callback does not keep the loop running, for example
    /// a timer for cleanup. An unknown identifier is ignored. Returns the
    /// identifier.
    pub fn unreference(callback_id: &str) -> String {
        driver::with(|driver| {
            if let Some(traces) = &mut driver.traces {
                traces.unreferenced(callback_id);
            }
            driver.unreference(callback_id)
        })
    }

    /// `setErrorHandler()`: `handler` receives the exceptions callbacks
    /// throw. Returns the previous handler's description, the closure
    /// `getErrorHandler()` would have returned.
    #[track_caller]
    pub fn set_error_handler<F: FnMut(Thrown) -> CallbackResult + 'static>(
        handler: F,
    ) -> Option<String> {
        let description = describe_closure::<F>(Location::caller());
        let handler = ErrorHandler {
            closure: Box::new(handler),
            description,
        };
        Self::replace_error_handler(Some(handler))
    }

    /// `setErrorHandler(null)`. Returns the previous handler's description.
    pub fn clear_error_handler() -> Option<String> {
        Self::replace_error_handler(None)
    }

    fn replace_error_handler(handler: Option<ErrorHandler>) -> Option<String> {
        let previous = driver::with(|driver| {
            driver.error_handler_generation += 1;
            mem::replace(&mut driver.error_handler, handler)
        });
        previous.map(|previous| previous.description)
    }

    /// `getErrorHandler()`: the description of the error handler, if any.
    pub fn get_error_handler() -> Option<String> {
        driver::with(|driver| {
            driver
                .error_handler
                .as_ref()
                .map(|handler| handler.description.clone())
        })
    }

    /// `TracingDriver::dump()`: the callbacks that keep the loop running, with
    /// where they were created. `None` when the driver is not a
    /// [`TracingDriver`](crate::TracingDriver).
    pub fn dump() -> Option<String> {
        driver::with(|driver| driver.traces.as_ref().map(Tracing::dump))
    }

    /// `getIdentifiers()`: of all callbacks that are not cancelled.
    pub fn get_identifiers() -> Vec<String> {
        driver::with(|driver| driver.get_identifiers())
    }

    /// `getType()`: what the callback waits for.
    ///
    /// # Errors
    ///
    /// An `InvalidCallbackError` for an unknown identifier.
    pub fn get_type(callback_id: &str) -> Result<CallbackType, Thrown> {
        driver::with(|driver| driver.get_type(callback_id))
    }

    /// `isEnabled()`.
    ///
    /// # Errors
    ///
    /// An `InvalidCallbackError` for an unknown identifier.
    pub fn is_enabled(callback_id: &str) -> Result<bool, Thrown> {
        driver::with(|driver| driver.is_enabled(callback_id))
    }

    /// `isReferenced()`: whether the callback keeps the loop running.
    ///
    /// # Errors
    ///
    /// An `InvalidCallbackError` for an unknown identifier.
    pub fn is_referenced(callback_id: &str) -> Result<bool, Thrown> {
        driver::with(|driver| driver.is_referenced(callback_id))
    }

    /// `getDriver()->isRunning()`.
    pub fn is_running() -> bool {
        driver::with(|driver| driver.is_running())
    }

    /// `getDriver()->stop()`: the loop returns after the current tick.
    pub fn stop() {
        driver::with(Driver::stop);
    }

    /// `getSuspension()`: the suspension of the current callback, or of `{main}`.
    /// It stops this function, and the loop runs other callbacks until something
    /// resumes it.
    pub fn get_suspension() -> Suspension {
        Suspension::get()
    }

    /// `run()`: runs the loop until no enabled and referenced callback is
    /// left, or [`EventLoop::stop`] is called.
    pub fn run() -> Result<(), Thrown> {
        if driver::with(|driver| driver.executing()) {
            return Err(error::error("The event loop is already running"));
        }
        match driver::run_callback()? {
            None => Ok(()),
            Some(Interrupt::Throw(exception)) => Err(exception),
            Some(Interrupt::Resume(_)) => Err(error::error(
                "Interrupt from event loop must throw an exception: Revolt\\EventLoop\\Internal\\DriverSuspension::resume()",
            )),
        }
    }
}
