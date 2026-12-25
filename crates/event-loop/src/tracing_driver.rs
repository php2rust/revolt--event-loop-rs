//! A driver that records where callbacks are created and cancelled.
//!
//! Upstream: revolt/event-loop src/EventLoop/Driver/TracingDriver.php

use std::backtrace::Backtrace;
use std::collections::{HashMap, HashSet};
use std::panic::Location;

use indexmap::IndexSet;
use php2rs_compatibility_tools::value::Thrown;

use crate::driver::Driver;
use crate::error::InvalidCallbackError;

/// `Revolt\EventLoop\Driver\TracingDriver`: a driver that records a stack
/// trace for each callback, for debugging.
///
/// Install it with [`EventLoop::set_driver`](crate::EventLoop::set_driver),
/// or set the environment variable `REVOLT_DRIVER_DEBUG_TRACE`. An
/// [`InvalidCallbackError`] then tells where the callback was created and
/// cancelled, and [`EventLoop::dump`](crate::EventLoop::dump) lists the
/// callbacks that keep the loop running. The traces are never freed.
#[derive(Debug)]
pub struct TracingDriver {
    driver: Driver,
}

impl TracingDriver {
    /// A tracing driver around `driver`.
    pub const fn new(driver: Driver) -> Self {
        Self { driver }
    }
}

impl From<TracingDriver> for Driver {
    fn from(tracing: TracingDriver) -> Self {
        let mut driver = tracing.driver;
        driver.traces.get_or_insert_default();
        driver
    }
}

/// `debug_backtrace()` in a method of the driver. It is formatted only when
/// it is shown, because that is the slow part.
struct Trace {
    method: &'static str,
    /// Where `method` was called; `None` when the loop itself called it.
    location: Option<&'static Location<'static>>,
    backtrace: Backtrace,
}

impl Trace {
    fn capture(method: &'static str, location: Option<&'static Location<'static>>) -> Self {
        Self {
            method,
            location,
            backtrace: Backtrace::force_capture(),
        }
    }

    /// `formatStacktrace()`.
    fn format(&self) -> String {
        let method = format!("EventLoop::{}", self.method);
        let mut lines = vec![self.location.map_or_else(
            || format!("#0 {method}()"),
            |location| format!("#0 {}:{} {method}()", location.file(), location.line()),
        )];
        if self.location.is_some() {
            let frames = parse_frames(&self.backtrace.to_string());
            let callers = frames
                .iter()
                // A symbol name has the type as `EventLoop` or as `<EventLoop>`.
                .position(|frame| frame.function.replace('>', "").contains(&method))
                .map_or(&[][..], |method| &frames[method + 1..]);
            // As in PHP, a line has the called function and where it is called from.
            for (index, frame) in callers.iter().enumerate() {
                let call_site = callers
                    .get(index + 1)
                    .and_then(|caller| caller.call_site.as_ref())
                    .map_or_else(String::new, |call_site| format!("{call_site} "));
                lines.push(format!("#{} {call_site}{}()", index + 1, frame.function));
            }
        }
        lines.join("\n")
    }
}

/// A frame of a printed [`Backtrace`].
struct Frame {
    function: String,
    /// `file:line`, when the program has debug information.
    call_site: Option<String>,
}

/// Reads the frames of a printed [`Backtrace`]: `index: function`, then
/// `at file:line:column`. The standard library has no other stable access.
fn parse_frames(backtrace: &str) -> Vec<Frame> {
    let mut frames = Vec::<Frame>::new();
    for line in backtrace.lines().map(str::trim) {
        if let Some(call_site) = line.strip_prefix("at ") {
            if let Some(frame) = frames.last_mut() {
                let line_end = call_site.rfind(':').unwrap_or(call_site.len());
                frame.call_site = Some(call_site[..line_end].to_owned());
            }
        } else if let Some((index, function)) = line.split_once(": ")
            && index.bytes().all(|byte| byte.is_ascii_digit())
        {
            frames.push(Frame {
                function: function.to_owned(),
                call_site: None,
            });
        }
    }
    frames
}

/// The properties of `TracingDriver`.
#[derive(Default)]
pub struct Tracing {
    enabled_callbacks: IndexSet<String>,
    unreferenced_callbacks: HashSet<String>,
    creation_traces: HashMap<String, Trace>,
    cancel_traces: HashMap<String, Trace>,
}

impl Tracing {
    /// After `defer()`, `delay()`, `repeat()`, `onReadable()`,
    /// `onWritable()` and `onSignal()`.
    pub(crate) fn created(
        &mut self,
        callback_id: &str,
        method: &'static str,
        location: &'static Location<'static>,
    ) {
        self.creation_traces.insert(
            callback_id.to_owned(),
            Trace::capture(method, Some(location)),
        );
        self.enabled_callbacks.insert(callback_id.to_owned());
    }

    /// After `enable()`.
    pub(crate) fn enabled(&mut self, callback_id: &str) {
        self.enabled_callbacks.insert(callback_id.to_owned());
    }

    /// After `cancel()`; without a location when the loop cancels a callback
    /// that runs only once.
    pub(crate) fn cancelled(
        &mut self,
        callback_id: &str,
        location: Option<&'static Location<'static>>,
    ) {
        self.cancel_traces
            .entry(callback_id.to_owned())
            .or_insert_with(|| Trace::capture("cancel", location));
        self.enabled_callbacks.shift_remove(callback_id);
        self.unreferenced_callbacks.remove(callback_id);
    }

    /// After `disable()`.
    pub(crate) fn disabled(&mut self, callback_id: &str) {
        self.enabled_callbacks.shift_remove(callback_id);
    }

    /// After `reference()`.
    pub(crate) fn referenced(&mut self, callback_id: &str) {
        self.unreferenced_callbacks.remove(callback_id);
    }

    /// After `unreference()`.
    pub(crate) fn unreferenced(&mut self, callback_id: &str) {
        self.unreferenced_callbacks.insert(callback_id.to_owned());
    }

    /// Adds the traces of a callback to the error about it.
    pub(crate) fn add_info(&self, callback_id: &str, error: Thrown) -> Thrown {
        let error = InvalidCallbackError::add_info(
            error,
            "Creation trace",
            &self.get_creation_trace(callback_id),
        );
        InvalidCallbackError::add_info(
            error,
            "Cancellation trace",
            &self.get_cancel_trace(callback_id),
        )
    }

    /// `dump()`.
    pub(crate) fn dump(&self) -> String {
        let mut dump = "Enabled, referenced callbacks keeping the loop running: ".to_owned();
        for callback_id in &self.enabled_callbacks {
            if self.unreferenced_callbacks.contains(callback_id) {
                continue;
            }
            dump.push_str("Callback identifier: ");
            dump.push_str(callback_id);
            dump.push_str("\r\n");
            dump.push_str(&self.get_creation_trace(callback_id));
            dump.push_str("\r\n\r\n");
        }
        dump.truncate(dump.trim_end().len());
        dump
    }

    fn get_creation_trace(&self, callback_id: &str) -> String {
        self.creation_traces
            .get(callback_id)
            .map_or_else(|| "No creation trace, yet.".to_owned(), Trace::format)
    }

    fn get_cancel_trace(&self, callback_id: &str) -> String {
        self.cancel_traces
            .get(callback_id)
            .map_or_else(|| "No cancellation trace, yet.".to_owned(), Trace::format)
    }
}
