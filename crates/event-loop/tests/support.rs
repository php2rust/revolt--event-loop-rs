//! Helpers for the ported tests: PHP's output buffer, shared variables and
//! signals.
//!
//! Upstream: none

use std::cell::RefCell;
use std::fmt::Display;
use std::sync::{Mutex, MutexGuard};

use php2rs_compatibility_tools::value::Thrown;
use php2rs_revolt_event_loop::EventLoop;
use signal_hook::low_level;

thread_local! {
    static OUTPUT: RefCell<String> = const { RefCell::new(String::new()) };
}

/// `echo`, into this test's output.
pub fn echo(text: impl Display) {
    OUTPUT.with_borrow_mut(|output| output.push_str(&text.to_string()));
}

/// What this test echoed (`expectOutputString()`).
pub fn output() -> String {
    OUTPUT.with_borrow(Clone::clone)
}

/// A variable the test and its closures share, as PHP's `use (&$var)`.
pub fn shared<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// `DriverTest::start()`: registers callbacks, then runs the loop.
pub fn start(callbacks: impl FnOnce()) -> Result<(), Thrown> {
    callbacks();
    EventLoop::run()
}

/// Serialises the tests that send signals: signal handlers are process-wide,
/// so a signal reaches every test that waits for it.
pub fn signals() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap()
}

/// `posix_kill(getmypid(), $signal)`.
pub fn kill(signal: i32) {
    low_level::raise(signal).unwrap();
}

/// `new $class($message)`.
pub fn exception(class: &str, message: &str) -> Thrown {
    Thrown::new(class, message, 0)
}

/// `$e->getPrevious()`.
pub fn previous(exception: &Thrown) -> &Thrown {
    exception.previous.as_deref().unwrap()
}
