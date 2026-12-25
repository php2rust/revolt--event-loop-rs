//! Suspending `{main}` until a callback resumes it.
//!
//! Upstream: revolt/event-loop src/EventLoop/Suspension.php src/EventLoop/Internal/DriverSuspension.php

use php2rs_compatibility_tools::value::{Thrown, Value};

use crate::driver::{self, Interrupt, SuspensionState};
use crate::error;

/// `Revolt\EventLoop\Suspension` of `{main}`: [`Suspension::suspend`] runs
/// the loop until a callback calls [`Suspension::resume`] or
/// [`Suspension::throw`].
///
/// PHP also suspends fibers; there are none here, so a suspension got inside
/// a callback cannot suspend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suspension {
    /// The `{main}` suspension's generation: a new one starts when the
    /// previous one dies.
    generation: u64,
    /// Got inside a callback: upstream's suspension of a fiber.
    in_callback: bool,
}

impl Suspension {
    /// `EventLoop::getSuspension()`.
    pub(crate) fn get() -> Self {
        driver::with(|driver| {
            if driver.executing() {
                return Self {
                    generation: 0,
                    in_callback: true,
                };
            }
            let generation = driver.main_suspension;
            driver
                .suspensions
                .entry(generation)
                .or_insert(SuspensionState::Idle);
            Self {
                generation,
                in_callback: false,
            }
        })
    }

    fn state(self) -> SuspensionState {
        driver::with(|driver| {
            driver
                .suspensions
                .get(&self.generation)
                .copied()
                .unwrap_or(SuspensionState::Idle)
        })
    }

    fn set_state(self, state: SuspensionState) {
        driver::with(|driver| {
            driver.suspensions.insert(self.generation, state);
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
        if self.in_callback {
            return Err(error::error(not_pending));
        }
        match self.state() {
            // Ignore spurious resumes to old dead {main} suspension.
            SuspensionState::Dead => Ok(()),
            SuspensionState::Idle => Err(error::error(not_pending)),
            SuspensionState::Pending => {
                self.set_state(SuspensionState::Idle);
                // Suspend event loop fiber to {main}.
                driver::with(|driver| driver.set_interrupt(interrupt));
                Ok(())
            }
        }
    }

    /// `suspend()`: runs the loop until this suspension is resumed, and
    /// returns the value it is resumed with.
    pub fn suspend(self) -> Result<Value, Thrown> {
        if self.in_callback {
            return Err(error::error(
                "Can't suspend inside an event loop callback: the Rust port of revolt/event-loop has no fibers",
            ));
        }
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
        if driver::with(|driver| driver.executing()) {
            return Err(error::error("Must not call suspend() from another fiber"));
        }
        self.set_state(SuspensionState::Pending);
        // Awaiting from {main}.
        let result = driver::run_callback()?;
        if self.state() == SuspensionState::Pending {
            // This is now a dead {main} suspension.
            driver::with(|driver| {
                driver
                    .suspensions
                    .insert(self.generation, SuspensionState::Dead);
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
