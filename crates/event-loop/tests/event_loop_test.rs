//! Upstream: revolt/event-loop test/EventLoopTest.php
//!
//! The tests of fibers suspended inside callbacks are not ported: Rust has
//! no fibers (see `parity/`).

use std::cell::Cell;
use std::io::{self, Write};
use std::os::unix::net::UnixStream;

use php_value::Value;
use revolt_event_loop::{CallbackType, EventLoop, UNCAUGHT_THROWABLE};

use crate::support::{exception, previous, shared};

#[test]
fn testDelayWithNegativeDelay() {
    let error = EventLoop::delay(-1.0, |_| Ok(())).unwrap_err();
    assert_eq!("Error", error.class);
}

#[test]
fn testRepeatWithNegativeInterval() {
    let error = EventLoop::repeat(-1.0, |_| Ok(())).unwrap_err();
    assert_eq!("Error", error.class);
}

#[test]
fn testOnReadable() {
    let (mut ends0, ends1) = UnixStream::pair().unwrap();
    ends0.write_all(b"trigger readability callback").unwrap();
    let count = shared(Cell::new(0));
    let suspension = EventLoop::get_suspension();
    EventLoop::on_readable(ends1, move |callback_id, _| {
        EventLoop::cancel(callback_id);
        count.set(count.get() + 1);
        suspension.resume(Value::Null)
    });
    suspension.suspend().unwrap();
    assert_eq!(1, count.get());
}

#[test]
fn testOnWritable() {
    let count = shared(Cell::new(0));
    let suspension = EventLoop::get_suspension();
    EventLoop::on_writable(io::stdout(), move |callback_id, _| {
        EventLoop::cancel(callback_id);
        count.set(count.get() + 1);
        suspension.resume(Value::Null)
    });
    suspension.suspend().unwrap();
    assert_eq!(1, count.get());
}

#[test]
fn testRun() {
    let invoked = shared(Cell::new(false));
    EventLoop::defer(|_| {
        invoked.set(true);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert!(invoked.get());
}

#[test]
fn testRunAfterSuspension() {
    let suspension = EventLoop::get_suspension();
    EventLoop::defer(move |_| suspension.resume(Value::from("test")));
    assert_eq!(Value::from("test"), suspension.suspend().unwrap());
    let invoked = shared(Cell::new(false));
    EventLoop::defer(|_| {
        invoked.set(true);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert!(invoked.get());
}

#[test]
fn testSuspensionAfterRun() {
    let invoked = shared(Cell::new(false));
    EventLoop::defer(|_| {
        invoked.set(true);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert!(invoked.get());
    let suspension = EventLoop::get_suspension();
    EventLoop::defer(move |_| suspension.resume(Value::from("test")));
    assert_eq!(Value::from("test"), suspension.suspend().unwrap());
}

#[test]
fn testSuspensionThrowingErrorViaInterrupt() {
    let suspension = EventLoop::get_suspension();
    let error = exception("Error", "Test error");
    let thrown = error.clone();
    EventLoop::queue(move || Err(thrown));
    let t = suspension.suspend().expect_err("Error was not thrown");
    assert_eq!(UNCAUGHT_THROWABLE, t.class);
    assert_eq!(&error, previous(&t));
    // Calling resume on the same suspension should not throw an Error.
    suspension.resume(Value::Null).unwrap();
    // Calling throw on the same suspension should not throw an Error.
    suspension.throw(exception("RuntimeException", "")).unwrap();
    // Calling suspend on the same suspension should throw an Error.
    let e = suspension.suspend().expect_err("Error was not thrown");
    assert!(
        e.message
            .to_string()
            .contains("suspended after an uncaught exception")
    );
    // Creating a new Suspension and re-entering the event loop (e.g. in a shutdown function) should work.
    let suspension = EventLoop::get_suspension();
    EventLoop::queue(move || suspension.resume(Value::Null));
    suspension.suspend().unwrap();
}

#[test]
fn testSuspensionThrowingErrorViaInterrupt2() {
    let suspension = EventLoop::get_suspension();
    let error = exception("Error", "Test error");
    let thrown = error.clone();
    EventLoop::queue(move || Err(thrown));
    EventLoop::queue(move || suspension.resume(Value::Int(123)));
    let t = suspension.suspend().expect_err("Error was not thrown");
    assert_eq!(UNCAUGHT_THROWABLE, t.class);
    assert_eq!(&error, previous(&t));
    // Calling resume on the same suspension should not throw an Error.
    suspension.resume(Value::Null).unwrap();
    // Calling throw on the same suspension should not throw an Error.
    suspension.throw(exception("RuntimeException", "")).unwrap();
    // Calling suspend on the same suspension should throw an Error.
    let e = suspension.suspend().expect_err("Error was not thrown");
    assert!(
        e.message
            .to_string()
            .contains("suspended after an uncaught exception")
    );
    // Creating a new Suspension and re-entering the event loop (e.g. in a shutdown function) should work.
    let suspension = EventLoop::get_suspension();
    EventLoop::queue(move || suspension.resume(Value::Int(321)));
    assert_eq!(Value::Int(321), suspension.suspend().unwrap());
}

#[test]
fn testReflection() {
    assert_eq!(Vec::<String>::new(), EventLoop::get_identifiers());
    let id = EventLoop::delay(5.0, |_| Ok(())).unwrap();
    assert_eq!(vec![id.clone()], EventLoop::get_identifiers());
    assert_eq!(CallbackType::Delay, EventLoop::get_type(&id).unwrap());
    assert!(EventLoop::is_referenced(&id).unwrap());
    assert!(EventLoop::is_enabled(&id).unwrap());
    EventLoop::disable(&id);
    assert!(!EventLoop::is_enabled(&id).unwrap());
    assert!(EventLoop::is_referenced(&id).unwrap());
    EventLoop::unreference(&id);
    assert!(!EventLoop::is_enabled(&id).unwrap());
    assert!(!EventLoop::is_referenced(&id).unwrap());
    EventLoop::enable(&id).unwrap();
    assert!(EventLoop::is_enabled(&id).unwrap());
    assert!(!EventLoop::is_referenced(&id).unwrap());
    EventLoop::reference(&id).unwrap();
    assert!(EventLoop::is_enabled(&id).unwrap());
    assert!(EventLoop::is_referenced(&id).unwrap());
    EventLoop::cancel(&id);
    assert_eq!(Vec::<String>::new(), EventLoop::get_identifiers());
}

#[test]
fn testRunInFiber() {
    EventLoop::queue(EventLoop::run);
    let error = EventLoop::run().unwrap_err();
    // `UncaughtThrowable` extends `\Error`; its message names the cause.
    assert!(
        error
            .message
            .to_string()
            .contains("The event loop is already running")
    );
}
