//! The static facade of the event loop.
//!
//! Upstream: revolt/event-loop src/EventLoop.php src/EventLoop/DriverFactory.php

use std::mem;
#[cfg(unix)]
use std::os::fd::AsFd;
use std::panic::Location;

use php_value::Thrown;

use crate::callback_type::CallbackType;
use crate::driver::{self, CallbackResult, Closure, Driver, ErrorHandler, Interrupt, Kind};
use crate::error::{self, describe_closure};
use crate::suspension::Suspension;

/// `Revolt\EventLoop`: the event loop of the current thread.
///
/// Every thread has its own driver, made on first use (upstream's
/// `DriverFactory` picks `StreamSelectDriver` without extensions; this port
/// has that one driver).
#[derive(Debug)]
pub struct EventLoop;

impl EventLoop {
    /// `setDriver()`: replaces this thread's driver.
    pub fn set_driver(driver: Driver) -> Result<(), Thrown> {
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
        let description = describe_closure::<F>(Location::caller());
        driver::with(|driver| driver.queue(Box::new(closure), description));
    }

    /// `defer()`: runs `closure` in the next tick.
    #[track_caller]
    pub fn defer<F: FnMut(&str) -> CallbackResult + 'static>(closure: F) -> String {
        let description = describe_closure::<F>(Location::caller());
        driver::with(|driver| {
            driver.add(Kind::Defer, Closure::Plain(Box::new(closure)), description)
        })
    }

    /// `delay()`: runs `closure` once, `delay` seconds from now.
    #[track_caller]
    pub fn delay<F: FnMut(&str) -> CallbackResult + 'static>(
        delay: f64,
        closure: F,
    ) -> Result<String, Thrown> {
        let description = describe_closure::<F>(Location::caller());
        driver::with(|driver| driver.timer(delay, false, Box::new(closure), description))
    }

    /// `repeat()`: runs `closure` every `interval` seconds.
    #[track_caller]
    pub fn repeat<F: FnMut(&str) -> CallbackResult + 'static>(
        interval: f64,
        closure: F,
    ) -> Result<String, Thrown> {
        let description = describe_closure::<F>(Location::caller());
        driver::with(|driver| driver.timer(interval, true, Box::new(closure), description))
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
        Self::on_stream(stream, closure, Kind::Readable, Location::caller())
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
        Self::on_stream(stream, closure, Kind::Writable, Location::caller())
    }

    #[cfg(unix)]
    fn on_stream<S, F>(
        stream: S,
        closure: F,
        kind: fn(i32) -> Kind,
        location: &Location<'_>,
    ) -> String
    where
        S: AsFd + 'static,
        F: FnMut(&str, &S) -> CallbackResult + 'static,
    {
        let description = describe_closure::<F>(location);
        let kind = kind(driver::descriptor(&stream));
        let watch = driver::Watch { stream, closure };
        driver::with(|driver| driver.add(kind, Closure::Stream(Box::new(watch)), description))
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
        let description = describe_closure::<F>(Location::caller());
        Ok(driver::with(|driver| {
            driver.add(
                Kind::Signal(signal),
                Closure::Signal(Box::new(closure)),
                description,
            )
        }))
    }

    /// `enable()`.
    pub fn enable(callback_id: &str) -> Result<String, Thrown> {
        driver::with(|driver| driver.enable(callback_id))
    }

    /// `disable()`.
    pub fn disable(callback_id: &str) -> String {
        driver::with(|driver| driver.disable(callback_id))
    }

    /// `cancel()`.
    pub fn cancel(callback_id: &str) {
        let removed = driver::with(|driver| driver.cancel(callback_id));
        drop(removed);
    }

    /// `reference()`.
    pub fn reference(callback_id: &str) -> Result<String, Thrown> {
        driver::with(|driver| driver.reference(callback_id))
    }

    /// `unreference()`.
    pub fn unreference(callback_id: &str) -> String {
        driver::with(|driver| driver.unreference(callback_id))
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

    /// `getIdentifiers()`.
    pub fn get_identifiers() -> Vec<String> {
        driver::with(|driver| driver.get_identifiers())
    }

    /// `getType()`.
    pub fn get_type(callback_id: &str) -> Result<CallbackType, Thrown> {
        driver::with(|driver| driver.get_type(callback_id))
    }

    /// `isEnabled()`.
    pub fn is_enabled(callback_id: &str) -> Result<bool, Thrown> {
        driver::with(|driver| driver.is_enabled(callback_id))
    }

    /// `isReferenced()`.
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

    /// `getSuspension()`.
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
