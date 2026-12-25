//! Upstream: revolt/event-loop test/FiberLocalTest.php
//!
//! The tests that suspend inside a callback are not ported: Rust has no
//! fibers (see `parity/`).

use std::cell::Cell;

use php2rs_compatibility_tools::value::Value;
use php2rs_revolt_event_loop::{EventLoop, FiberLocal};

use crate::support::{exception, shared};

/// `new FiberLocal(fn () => 'initial')`.
fn initial() -> &'static FiberLocal<&'static str> {
    shared(FiberLocal::new(|| Ok("initial")))
}

#[test]
fn test() {
    let fiber_local = initial();
    assert_eq!("initial", fiber_local.get().unwrap());
    let suspension = EventLoop::get_suspension();
    EventLoop::queue(move || suspension.resume(Value::from(fiber_local.get()?)));
    assert_eq!(Value::from("initial"), suspension.suspend().unwrap());
    EventLoop::queue(move || {
        fiber_local.set("fiber");
        suspension.resume(Value::from(fiber_local.get()?))
    });
    assert_eq!(Value::from("fiber"), suspension.suspend().unwrap());
    assert_eq!("initial", fiber_local.get().unwrap());
}

// Upstream also compares Fiber::getCurrent() of the two callbacks here and
// in the next test; there are no fiber objects in this port.
#[test]
fn testCallbackFiberClear() {
    let fiber_local = initial();
    let suspension = EventLoop::get_suspension();
    EventLoop::defer(|_| {
        fiber_local.set("fiber");
        Ok(())
    });
    EventLoop::defer(move |_| suspension.resume(Value::from(fiber_local.get()?)));
    assert_eq!(Value::from("initial"), suspension.suspend().unwrap());
}

#[test]
fn testMicrotaskFiberClear() {
    let fiber_local = initial();
    let suspension = EventLoop::get_suspension();
    EventLoop::queue(|| {
        fiber_local.set("fiber");
        Ok(())
    });
    EventLoop::queue(move || suspension.resume(Value::from(fiber_local.get()?)));
    assert_eq!(Value::from("initial"), suspension.suspend().unwrap());
}

#[test]
fn testInitializeWithNull() {
    let invoked = shared(Cell::new(0));
    let fiber_local = FiberLocal::new(|| {
        invoked.set(invoked.get() + 1);
        Ok(Value::Null)
    });
    assert_eq!(Value::Null, fiber_local.get().unwrap());
    assert_eq!(Value::Null, fiber_local.get().unwrap());
    assert_eq!(1, invoked.get());
}

#[test]
fn testInitializeThrow() {
    let fiber_local = FiberLocal::<Value>::new(|| Err(exception("Exception", "test")));
    assert_eq!("Exception", fiber_local.get().unwrap_err().class);
    // throws repeatedly
    assert_eq!("Exception", fiber_local.get().unwrap_err().class);
    fiber_local.set(Value::Null);
    assert_eq!(Value::Null, fiber_local.get().unwrap());
    fiber_local.unset();
    assert_eq!("Exception", fiber_local.get().unwrap_err().class);
}

/// The parts of upstream's `testManualClear()` that need no fibers.
#[test]
fn clear_forgets_only_the_values_of_the_caller() {
    let fiber_local = initial();
    fiber_local.set("main");
    EventLoop::defer(|_| {
        assert_eq!("initial", fiber_local.get()?);
        fiber_local.set("fiber");
        FiberLocal::clear();
        assert_eq!("initial", fiber_local.get()?);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert_eq!("main", fiber_local.get().unwrap());
    FiberLocal::clear();
    assert_eq!("initial", fiber_local.get().unwrap());
}
