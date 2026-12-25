//! Tests of the traces, which upstream has no tests for.
//!
//! Upstream: none

use std::env;
use std::process::Command;

use php2rs_compatibility_tools::value::Value;
use php2rs_revolt_event_loop::{
    CallbackResult, Driver, EventLoop, INVALID_CALLBACK_ERROR, InvalidCallbackError, TracingDriver,
};

#[expect(clippy::unnecessary_wraps, reason = "the signature of a callback")]
const fn noop(_: &str) -> CallbackResult {
    Ok(())
}

fn set_up() {
    EventLoop::set_driver(TracingDriver::new(Driver::new())).unwrap();
}

#[test]
fn error_has_the_creation_and_cancellation_traces() {
    set_up();
    let line = line!() + 1;
    let id = EventLoop::defer(noop);
    EventLoop::cancel(&id);
    for error in [
        EventLoop::enable(&id).unwrap_err(),
        EventLoop::reference(&id).unwrap_err(),
    ] {
        assert_eq!(INVALID_CALLBACK_ERROR, error.class);
        let message = error.message.to_string();
        let file = file!();
        assert!(
            message.starts_with(&format!(
                "Invalid callback identifier a\r\n\r\nCreation trace: #0 {file}:{line} EventLoop::defer()\n#1 "
            )),
            "{message}"
        );
        assert!(
            message.contains(&format!(
                "\r\n\r\nCancellation trace: #0 {file}:{} EventLoop::cancel()\n#1 ",
                line + 1
            )),
            "{message}"
        );
        assert!(message.contains("error_has_the_creation_and_cancellation_traces"));
    }
}

#[test]
fn error_for_an_unknown_callback_has_no_traces() {
    set_up();
    let error = EventLoop::enable("nonexistent").unwrap_err();
    assert_eq!(
        "Invalid callback identifier nonexistent\r\n\r\nCreation trace: No creation trace, yet.\r\n\r\nCancellation trace: No cancellation trace, yet.",
        error.message.to_string()
    );
}

#[test]
fn add_info_replaces_the_message_of_the_same_key() {
    let error = InvalidCallbackError::invalid_identifier("a");
    let error = InvalidCallbackError::add_info(error, "one", "1");
    let error = InvalidCallbackError::add_info(error, "two", "2");
    let error = InvalidCallbackError::add_info(error, "one", "3");
    assert_eq!(
        "Invalid callback identifier a\r\n\r\none: 3\r\n\r\ntwo: 2",
        error.message.to_string()
    );
}

#[test]
fn a_callback_that_ran_is_cancelled_by_the_loop() {
    set_up();
    let id = EventLoop::defer(noop);
    EventLoop::run().unwrap();
    let message = EventLoop::enable(&id).unwrap_err().message.to_string();
    assert!(
        message.ends_with("\r\n\r\nCancellation trace: #0 EventLoop::cancel()"),
        "{message}"
    );
}

#[test]
fn dump_lists_the_callbacks_that_keep_the_loop_running() {
    const HEADER: &str = "Enabled, referenced callbacks keeping the loop running:";
    set_up();
    assert_eq!(Some(HEADER.to_owned()), EventLoop::dump());
    let kept = EventLoop::repeat(1.0, noop).unwrap();
    let disabled = EventLoop::delay(1.0, noop).unwrap();
    EventLoop::disable(&disabled);
    let unreferenced = EventLoop::defer(noop);
    EventLoop::unreference(&unreferenced);
    let dump = EventLoop::dump().unwrap();
    assert!(
        dump.starts_with(&format!("{HEADER} Callback identifier: {kept}\r\n#0 ")),
        "{dump}"
    );
    assert!(dump.contains("EventLoop::repeat()"));
    assert_eq!(1, dump.matches("Callback identifier: ").count());
    EventLoop::enable(&disabled).unwrap();
    EventLoop::reference(&unreferenced).unwrap();
    let dump = EventLoop::dump().unwrap();
    assert_eq!(3, dump.matches("Callback identifier: ").count());
}

#[test]
fn a_driver_without_traces_has_no_dump() {
    EventLoop::set_driver(Driver::new()).unwrap();
    assert_eq!(None, EventLoop::dump());
    let error = EventLoop::enable("a").unwrap_err();
    assert_eq!(None, error.property("info").map(Value::gettype));
}

/// `DriverFactory::create()`. The test runs itself again with the variable,
/// because a program cannot change its own environment safely.
#[test]
fn the_environment_variable_turns_the_traces_on() {
    const VALUE: &str = "REVOLT_TEST_EXPECT_TRACES";
    if let Some(expected) = env::var_os(VALUE) {
        assert_eq!(expected == "yes", EventLoop::dump().is_some());
        return;
    }
    for (value, expected) in [("1", "yes"), ("0", "no"), ("", "no")] {
        let status = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "driver::tracing_driver_test::the_environment_variable_turns_the_traces_on",
            ])
            .env("REVOLT_DRIVER_DEBUG_TRACE", value)
            .env(VALUE, expected)
            .output()
            .unwrap()
            .status;
        assert!(status.success(), "{value:?}");
    }
}
