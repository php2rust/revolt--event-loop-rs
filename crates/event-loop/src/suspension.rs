//! Suspending `{main}` or a callback until another callback resumes it.
//!
//! Upstream: revolt/event-loop src/EventLoop/Suspension.php src/EventLoop/Internal/DriverSuspension.php

use php2rs_compatibility_tools::value::{Thrown, Value};

use crate::driver::{self, Interrupt, SuspensionState, Target};
use crate::error;
use crate::event_loop::EventLoop;
use crate::fiber::{self, Yielded};

/// `Revolt\EventLoop\Suspension` of `{main}` or of a callback.
///
/// In `{main}`, [`Suspension::suspend`] runs the loop until a callback calls
/// [`Suspension::resume`] or [`Suspension::throw`]. In a callback, it stops
/// the callback, and the loop runs the other callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suspension {
    target: Target,
}

impl Suspension {
    /// `EventLoop::getSuspension()`.
    pub(crate) fn get() -> Self {
        driver::with(|driver| {
            let target = driver
                .current_fiber
                .map_or(Target::Main(driver.main_suspension), Target::Fiber);
            driver
                .suspensions
                .entry(target)
                .or_insert(SuspensionState::Idle);
            Self { target }
        })
    }

    fn state(self) -> SuspensionState {
        driver::with(|driver| {
            driver
                .suspensions
                .get(&self.target)
                .copied()
                .unwrap_or(SuspensionState::Idle)
        })
    }

    fn set_state(self, state: SuspensionState) {
        driver::with(|driver| {
            driver.suspensions.insert(self.target, state);
        });
    }

    /// `resume()`: the pending `suspend()` returns `value`.
    pub fn resume(self, value: Value) -> Result<(), Thrown> {
        self.wake(
            Interrupt::Resume(value),
            "Must call suspend() before calling resume()",
        )
    }

    /// `throw()`: the pending `suspend()` throws `throwable`.
    pub fn throw(self, throwable: Thrown) -> Result<(), Thrown> {
        self.wake(
            Interrupt::Throw(throwable),
            "Must call suspend() before calling throw()",
        )
    }

    fn wake(self, interrupt: Interrupt, not_pending: &str) -> Result<(), Thrown> {
        match self.state() {
            // Ignore spurious resumes to old dead {main} suspension.
            SuspensionState::Dead => Ok(()),
            SuspensionState::Idle => Err(error::error(not_pending)),
            SuspensionState::Pending => {
                self.set_state(SuspensionState::Idle);
                match self.target {
                    Target::Fiber(fiber) => EventLoop::queue(move || {
                        fiber::run(fiber, Some(interrupt));
                        Ok(())
                    }),
                    // Suspend event loop fiber to {main}.
                    Target::Main(_) => driver::with(|driver| driver.set_interrupt(interrupt)),
                }
                Ok(())
            }
        }
    }

    /// `suspend()`: waits until this suspension is resumed, and returns the
    /// value it is resumed with.
    ///
    /// A callback that nothing resumes stays suspended. Its variables are
    /// dropped when the thread ends or gets another driver.
    pub fn suspend(self) -> Result<Value, Thrown> {
        match self.state() {
            SuspensionState::Dead => {
                return Err(error::error(
                    "Suspension cannot be suspended after an uncaught exception is thrown from the event loop",
                ));
            }
            SuspensionState::Pending => {
                return Err(error::error(
                    "Must call resume() or throw() before calling suspend() again",
                ));
            }
            SuspensionState::Idle => {}
        }
        let fiber = driver::with(|driver| driver.current_fiber);
        if !matches!((self.target, fiber), (Target::Main(_), None))
            && fiber.map(Target::Fiber) != Some(self.target)
        {
            return Err(error::error("Must not call suspend() from another fiber"));
        }
        self.set_state(SuspensionState::Pending);
        if fiber.is_some() {
            // Awaiting from within a fiber.
            return match fiber::suspend(Yielded::Suspended) {
                Some(Interrupt::Resume(value)) => Ok(value),
                Some(Interrupt::Throw(exception)) => Err(exception),
                None => Ok(Value::Null),
            };
        }
        // Awaiting from {main}.
        let result = driver::run_callback()?;
        if self.state() == SuspensionState::Pending {
            // This is now a dead {main} suspension.
            driver::with(|driver| {
                driver
                    .suspensions
                    .insert(self.target, SuspensionState::Dead);
                driver.main_suspension += 1;
            });
            // Unwrap any uncaught exceptions from the event loop.
            if let Some(Interrupt::Throw(exception)) = result {
                return Err(exception);
            }
            return Err(error::error(
                "Event loop terminated without resuming the current suspension (the cause is either a fiber deadlock, or an incorrectly unreferenced/canceled watcher):",
            ));
        }
        match result {
            Some(Interrupt::Resume(value)) => Ok(value),
            Some(Interrupt::Throw(exception)) => Err(exception),
            None => Ok(Value::Null),
        }
    }
}
