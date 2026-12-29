//! The fibers that run callbacks, on the crate `generator`.
//!
//! PHP runs callbacks in a `\Fiber`. A fiber has its own stack, so a
//! callback can stop in the middle of a function call and continue later.
//! The driver owns the fibers of its thread, by number.
//!
//! Upstream: none

use std::cell::Cell;
use std::fmt;

use generator::{Generator, Gn};

use crate::driver::{self, Interrupt};
use crate::fiber_local;

/// The stack of a fiber: 2 MiB, as a Rust thread has. The system gives a
/// page of it when the fiber first uses that page.
const STACK_WORDS: usize = 2 * 1024 * 1024 / size_of::<usize>();

/// The number of a fiber. No two fibers of a thread have the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FiberId(u64);

/// Why a fiber gave the control back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Yielded {
    /// Upstream's `$internalSuspensionMarker`: the callback fiber waits for
    /// more callbacks.
    Marker,
    /// `Suspension::suspend()` of the code in the fiber.
    Suspended,
    /// The fiber returned: `isTerminated()`.
    Terminated,
}

/// The code of a fiber.
type Body = Box<dyn FnOnce(FiberId)>;

/// A fiber that does not run now.
pub struct Fiber {
    generator: Generator<'static, (), Yielded>,
    /// `None` after the start. The driver has it, because the closure of a
    /// `Generator` must be `Send`.
    body: Option<Body>,
}

impl fmt::Debug for Fiber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fiber").finish_non_exhaustive()
    }
}

/// `new \Fiber($body)`: `body` gets the number of its fiber.
pub fn create(body: impl FnOnce(FiberId) + 'static) -> FiberId {
    thread_local! {
        static NEXT_ID: Cell<u64> = const { Cell::new(0) };
    }
    let id = FiberId(NEXT_ID.replace(NEXT_ID.get() + 1));
    let generator = Gn::new_opt(STACK_WORDS, move || {
        if let Some(body) = driver::with(|driver| driver.starting.take()) {
            body(id);
        }
        Yielded::Terminated
    });
    let fiber = Fiber {
        generator,
        body: Some(Box::new(body)),
    };
    driver::with(|driver| driver.fibers.insert(id, fiber));
    id
}

/// `$fiber->start()`, or `$fiber->resume()` and `$fiber->throw()` with an
/// interrupt: runs the fiber until it suspends or returns. A fiber that
/// terminated before does nothing.
pub fn run(id: FiberId, interrupt: Option<Interrupt>) -> Yielded {
    let taken = driver::with(|driver| {
        let mut fiber = driver.fibers.remove(&id)?;
        driver.starting = fiber.body.take();
        driver.transfer = interrupt;
        Some((fiber, driver.current_fiber.replace(id)))
    });
    let Some((mut fiber, previous)) = taken else {
        return Yielded::Terminated;
    };
    let yielded = fiber.generator.resume().unwrap_or(Yielded::Terminated);
    if fiber.generator.is_done() {
        driver::with(|driver| {
            driver.current_fiber = previous;
            driver.forget_suspension(id);
        });
        fiber_local::forget(id);
        return Yielded::Terminated;
    }
    driver::with(|driver| {
        driver.current_fiber = previous;
        driver.fibers.insert(id, fiber);
    });
    yielded
}

/// `\Fiber::suspend()`: stops the current fiber, until [`run`] continues it.
/// Returns what `run` got.
#[expect(
    deprecated,
    reason = "the replacement, `Scope`, cannot go through the code of a callback"
)]
pub fn suspend(yielded: Yielded) -> Option<Interrupt> {
    generator::yield_with(yielded);
    driver::with(|driver| driver.transfer.take())
}
