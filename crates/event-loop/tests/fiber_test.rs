//! Callbacks that suspend.
//!
//! Upstream: revolt/event-loop test/EventLoopTest.php test/FiberLocalTest.php

use std::backtrace::Backtrace;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::mpsc;
use std::thread;

use php2rs_compatibility_tools::value::Value;
use php2rs_revolt_event_loop::{Driver, EventLoop, FiberLocal, Suspension, UNCAUGHT_THROWABLE};

use crate::support::{exception, previous, shared};

type Log = &'static RefCell<Vec<&'static str>>;

fn log() -> Log {
    shared(RefCell::default())
}

/// `\count((new \Exception())->getTrace())`.
fn depth() -> usize {
    let trace = Backtrace::force_capture().to_string();
    trace
        .lines()
        .filter(|line| !line.trim_start().starts_with("at "))
        .count()
}

#[test]
fn testSuspensionWithinFiber() {
    let invoked = shared(Cell::new(false));
    EventLoop::queue(|| {
        let suspension = EventLoop::get_suspension();
        EventLoop::defer(move |_| suspension.resume(Value::from("test")));
        assert_eq!(Value::from("test"), suspension.suspend()?);
        invoked.set(true);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert!(invoked.get());
}

#[test]
fn testDoubleResumeWithinFiber() {
    let suspension = EventLoop::get_suspension();
    EventLoop::queue(move || {
        suspension.resume(Value::Null)?;
        suspension.resume(Value::Null)
    });
    let error = suspension.suspend().unwrap_err();
    assert_eq!(UNCAUGHT_THROWABLE, error.class);
    assert!(
        error
            .message
            .to_string()
            .contains("Must call suspend() before calling resume()")
    );
}

#[test]
fn testSuspensionWithinCallback() {
    let received = shared(RefCell::new(Value::Null));
    EventLoop::defer(|_| {
        let suspension = EventLoop::get_suspension();
        EventLoop::defer(move |_| suspension.resume(Value::Int(42)));
        received.replace(suspension.suspend()?);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert_eq!(Value::Int(42), *received.borrow());
}

#[test]
fn testSuspensionWithinQueue() {
    let received = shared(RefCell::new(Value::Null));
    EventLoop::queue(|| {
        let suspension = EventLoop::get_suspension();
        EventLoop::defer(move |_| suspension.resume(Value::Int(42)));
        received.replace(suspension.suspend()?);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert_eq!(Value::Int(42), *received.borrow());
}

/// Upstream compares the memory; here, a leaked stack of 2 MiB for each of
/// the 10000 fibers would use up the address space of the test.
#[test]
fn testSuspensionWithinCallbackGarbageCollection() {
    let i = shared(Cell::new(0));
    EventLoop::repeat(0.0, |id| {
        let suspension = EventLoop::get_suspension();
        EventLoop::defer(move |_| suspension.resume(Value::Null));
        suspension.suspend()?;
        i.set(i.get() + 1);
        if i.get() == 10000 {
            EventLoop::cancel(id);
        }
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert_eq!(10000, i.get());
}

/// 25 callbacks that suspend, and note their depth when they continue.
fn suspend_and_note_the_depth(
    suspensions: &RefCell<Vec<Suspension>>,
    depths: &RefCell<Vec<usize>>,
) -> Result<(), php2rs_compatibility_tools::value::Thrown> {
    let suspension = EventLoop::get_suspension();
    suspensions.borrow_mut().push(suspension);
    suspension.suspend()?;
    depths.borrow_mut().push(depth());
    Ok(())
}

fn assert_same_depth(depths: &RefCell<Vec<usize>>) {
    let depths = depths.borrow();
    assert_eq!(25, depths.len());
    assert_eq!(1, depths.iter().collect::<HashSet<_>>().len(), "{depths:?}");
}

#[test]
fn testResumedQueueFibersDoNotNestInEachOther() {
    let suspensions = shared(RefCell::new(Vec::new()));
    let depths = shared(RefCell::new(Vec::new()));
    for _ in 0..25 {
        EventLoop::queue(|| suspend_and_note_the_depth(suspensions, depths));
    }
    EventLoop::defer(|_| {
        let suspensions = suspensions.borrow();
        suspensions.iter().try_for_each(|s| s.resume(Value::Null))
    });
    EventLoop::run().unwrap();
    assert_same_depth(depths);
}

#[test]
fn testResumedCallbackFibersDoNotNestInEachOther() {
    let suspensions = shared(RefCell::new(Vec::new()));
    let depths = shared(RefCell::new(Vec::new()));
    for _ in 0..25 {
        EventLoop::defer(|_| suspend_and_note_the_depth(suspensions, depths));
    }
    EventLoop::delay(0.0, |_| {
        let suspensions = suspensions.borrow();
        suspensions.iter().try_for_each(|s| s.resume(Value::Null))
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert_same_depth(depths);
}

#[test]
fn testDeferredCallbackDoesNotRunInsideResumedFiber() {
    let suspension = shared(Cell::new(None));
    let resuming = shared(Cell::new(0));
    let next = shared(Cell::new(1));
    EventLoop::queue(|| {
        suspension.set(Some(EventLoop::get_suspension()));
        EventLoop::get_suspension().suspend().map(drop)
    });
    EventLoop::defer(|_| {
        resuming.set(depth());
        suspension.get().unwrap().resume(Value::Null)
    });
    EventLoop::defer(|_| {
        next.set(depth());
        Ok(())
    });
    EventLoop::run().unwrap();
    // The frames of the two closures: one of them calls resume() after it.
    assert_eq!(resuming.get(), next.get());
}

#[test]
fn testResumedFibersRunInOrderWithQueuedMicrotasks() {
    let order = log();
    let first = shared(Cell::new(None));
    let second = shared(Cell::new(None));
    for (place, name) in [(first, "first"), (second, "second")] {
        EventLoop::queue(move || {
            let suspension = EventLoop::get_suspension();
            place.set(Some(suspension));
            suspension.suspend()?;
            order.borrow_mut().push(name);
            Ok(())
        });
    }
    EventLoop::defer(|_| {
        first.get().unwrap().resume(Value::Null)?;
        EventLoop::queue(|| {
            order.borrow_mut().push("microtask");
            Ok(())
        });
        second.get().unwrap().resume(Value::Null)
    });
    EventLoop::run().unwrap();
    assert_eq!(vec!["first", "microtask", "second"], *order.borrow());
}

#[test]
fn testExceptionFromResumedFiberLeavesNextMicrotaskToNextRun() {
    let error = exception("Exception", "test");
    let thrown = error.clone();
    let suspension = shared(Cell::new(None));
    let invoked = shared(Cell::new(false));
    EventLoop::queue(move || {
        suspension.set(Some(EventLoop::get_suspension()));
        EventLoop::get_suspension().suspend()?;
        Err(thrown)
    });
    EventLoop::defer(|_| {
        suspension.get().unwrap().resume(Value::Null)?;
        EventLoop::queue(|| {
            invoked.set(true);
            Ok(())
        });
        Ok(())
    });
    let throwable = EventLoop::run().expect_err("The exception must leave the event loop");
    assert_eq!(&error, previous(&throwable));
    assert!(!invoked.get());
    EventLoop::run().unwrap();
    assert!(invoked.get());
}

/// `new FiberLocal(fn () => 'initial')`.
fn initial() -> &'static FiberLocal<&'static str> {
    shared(FiberLocal::new(|| Ok("initial")))
}

#[test]
fn testManualClear() {
    let fiber_local = initial();
    assert_eq!("initial", fiber_local.get().unwrap());
    let suspension = EventLoop::get_suspension();
    let fiber_suspension = shared(Cell::new(None));
    EventLoop::queue(move || {
        let fiber = EventLoop::get_suspension();
        fiber_suspension.set(Some(fiber));
        fiber_local.set("fiber");
        suspension.resume(Value::from(fiber_local.get()?))?;
        fiber.suspend()?;
        suspension.resume(Value::from(fiber_local.get()?))?;
        fiber.suspend()?;
        FiberLocal::clear();
        suspension.resume(Value::from(fiber_local.get()?))
    });
    assert_eq!(Value::from("fiber"), suspension.suspend().unwrap());
    assert_eq!("initial", fiber_local.get().unwrap());
    FiberLocal::clear();
    let fiber = fiber_suspension.get().unwrap();
    fiber.resume(Value::Null).unwrap();
    assert_eq!(Value::from("fiber"), suspension.suspend().unwrap());
    assert_eq!("initial", fiber_local.get().unwrap());
    fiber.resume(Value::Null).unwrap();
    assert_eq!(Value::from("initial"), suspension.suspend().unwrap());
    assert_eq!("initial", fiber_local.get().unwrap());
}

#[test]
fn testMicrotaskAfterSuspension() {
    let fiber_local = initial();
    let main = EventLoop::get_suspension();
    EventLoop::queue(move || {
        fiber_local.set("fiber");
        let suspension = EventLoop::get_suspension();
        EventLoop::defer(move |_| suspension.resume(Value::Null));
        suspension.suspend()?;
        main.resume(Value::from(fiber_local.get()?))
    });
    assert_eq!(Value::from("fiber"), main.suspend().unwrap());
}

// The next tests are of this port.

#[test]
fn throw_and_the_wrong_order_of_calls_in_a_callback() {
    let log = log();
    EventLoop::defer(|_| {
        let suspension = EventLoop::get_suspension();
        assert_eq!(suspension, EventLoop::get_suspension());
        let error = suspension.throw(exception("Exception", "early"));
        assert_eq!(
            "Must call suspend() before calling throw()",
            error.unwrap_err().message.to_string()
        );
        EventLoop::defer(move |_| {
            assert_eq!(
                "Must call resume() or throw() before calling suspend() again",
                suspension.suspend().unwrap_err().message.to_string()
            );
            suspension.throw(exception("Exception", "thrown"))?;
            assert_eq!(
                "Must not call suspend() from another fiber",
                suspension.suspend().unwrap_err().message.to_string()
            );
            Ok(())
        });
        let error = suspension.suspend().unwrap_err();
        assert_eq!("thrown", error.message.to_string());
        log.borrow_mut().push("caught");
        Ok(())
    });
    EventLoop::run().unwrap();
    assert_eq!(vec!["caught"], *log.borrow());
}

#[test]
fn an_error_handler_can_suspend() {
    let log = log();
    EventLoop::set_error_handler(move |error| {
        let suspension = EventLoop::get_suspension();
        EventLoop::defer(move |_| {
            log.borrow_mut().push("other");
            suspension.resume(Value::Null)
        });
        suspension.suspend()?;
        assert_eq!("test", error.message.to_string());
        log.borrow_mut().push("handled");
        Ok(())
    });
    EventLoop::defer(|_| Err(exception("Exception", "test")));
    EventLoop::run().unwrap();
    assert_eq!(vec!["other", "handled"], *log.borrow());
}

struct Dropped(mpsc::Sender<&'static str>);

impl Drop for Dropped {
    fn drop(&mut self) {
        // A destructor can use the loop.
        EventLoop::get_identifiers();
        self.0.send("dropped").unwrap();
    }
}

/// A callback that nothing resumes.
fn suspend_forever(sender: mpsc::Sender<&'static str>) {
    EventLoop::defer(move |_| {
        let _finally = Dropped(sender.clone());
        EventLoop::get_suspension().suspend().map(drop)
    });
    EventLoop::run().unwrap();
}

#[test]
fn another_driver_drops_the_suspended_callbacks() {
    let (sender, receiver) = mpsc::channel();
    suspend_forever(sender);
    assert!(receiver.try_recv().is_err());
    EventLoop::set_driver(Driver::new()).unwrap();
    assert_eq!("dropped", receiver.try_recv().unwrap());
}

#[test]
fn the_end_of_the_thread_is_safe_with_a_suspended_callback() {
    let thread = thread::spawn(|| {
        EventLoop::defer(|_| EventLoop::get_suspension().suspend().map(drop));
        EventLoop::run().unwrap();
        EventLoop::defer(|_| Ok(()));
        EventLoop::run().unwrap();
    });
    thread.join().unwrap();
}
