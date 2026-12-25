//! The exceptions the loop throws, as [`Thrown`] values.
//!
//! Upstream: revolt/event-loop src/EventLoop/InvalidCallbackError.php src/EventLoop/UncaughtThrowable.php src/EventLoop/UnsupportedFeatureException.php src/EventLoop/Internal/ClosureHelper.php

use std::any;
use std::panic::Location;

use php2rs_compatibility_tools::value::{PhpArray, PhpString, Thrown, Value};

/// The class name of [`InvalidCallbackError`].
pub const INVALID_CALLBACK_ERROR: &str = "Revolt\\EventLoop\\InvalidCallbackError";
/// The class name of [`UncaughtThrowable`].
pub const UNCAUGHT_THROWABLE: &str = "Revolt\\EventLoop\\UncaughtThrowable";
/// The class name of [`UnsupportedFeatureException`].
pub const UNSUPPORTED_FEATURE_EXCEPTION: &str = "Revolt\\EventLoop\\UnsupportedFeatureException";

/// `ClosureHelper::getDescription()`: names a closure for error messages.
///
/// PHP gives the closure's name and where it is defined; here it is the
/// closure's Rust type name and where it was registered with the loop.
pub fn describe_closure<F: ?Sized>(location: &Location<'_>) -> String {
    format!(
        "{} defined in {}:{}",
        any::type_name::<F>(),
        location.file(),
        location.line()
    )
}

/// `Revolt\EventLoop\InvalidCallbackError`.
pub struct InvalidCallbackError;

impl InvalidCallbackError {
    /// `E_NONNULL_RETURN`.
    pub const E_NONNULL_RETURN: i64 = 1;
    /// `E_INVALID_IDENTIFIER`.
    pub const E_INVALID_IDENTIFIER: i64 = 2;

    /// `InvalidCallbackError::invalidIdentifier()`.
    pub fn invalid_identifier(callback_id: &str) -> Thrown {
        Self::build(
            callback_id,
            Self::E_INVALID_IDENTIFIER,
            format!("Invalid callback identifier {callback_id}"),
        )
    }

    fn build(callback_id: &str, code: i64, message: String) -> Thrown {
        Thrown::new(INVALID_CALLBACK_ERROR, message, code)
            .with_property("callbackId", Value::String(PhpString::from(callback_id)))
    }

    /// `addInfo()`: adds `message` under `key` to the message of an
    /// `InvalidCallbackError`.
    pub fn add_info(mut error: Thrown, key: &str, message: &str) -> Thrown {
        let raw_message = match error.property("rawMessage") {
            Some(Value::String(raw_message)) => raw_message.clone(),
            _ => error.message.clone(),
        };
        let mut info = match error.property("info") {
            Some(Value::Array(info)) => info.clone(),
            _ => PhpArray::new(),
        };
        info.insert(key, Value::from(message));
        let mut text = raw_message.as_bytes().to_vec();
        for (key, message) in info.iter() {
            text.extend_from_slice(b"\r\n\r\n");
            for part in [Value::from(key.clone()), Value::from(": "), message.clone()] {
                if let Value::String(part) = part {
                    text.extend_from_slice(part.as_bytes());
                }
            }
        }
        error.message = PhpString::from(text);
        error
            .with_property("rawMessage", Value::String(raw_message))
            .with_property("info", Value::Array(info))
    }

    /// `getCallbackId()` of an `InvalidCallbackError`.
    pub fn callback_id(error: &Thrown) -> Option<&[u8]> {
        match error.property("callbackId") {
            Some(Value::String(id)) => Some(id.as_bytes()),
            _ => None,
        }
    }
}

/// `Revolt\EventLoop\UncaughtThrowable`: what `run()` and `suspend()` throw
/// when a callback threw and no error handler took it.
pub struct UncaughtThrowable;

impl UncaughtThrowable {
    /// `UncaughtThrowable::throwingCallback()`.
    pub fn throwing_callback(closure: &str, previous: Thrown) -> Thrown {
        let class = Self::class_of(&previous);
        Self::build(
            format!(
                "Uncaught {class} thrown in event loop callback {closure}; use Revolt\\EventLoop::setErrorHandler() to gracefully handle such exceptions"
            ),
            previous,
        )
    }

    /// `UncaughtThrowable::throwingErrorHandler()`.
    pub fn throwing_error_handler(closure: &str, previous: Thrown) -> Thrown {
        let class = Self::class_of(&previous);
        Self::build(
            format!("Uncaught {class} thrown in event loop error handler {closure}"),
            previous,
        )
    }

    /// The class name, with the NUL byte of anonymous class names replaced.
    fn class_of(previous: &Thrown) -> String {
        previous.class.replace('\0', "@")
    }

    fn build(prefix: String, previous: Thrown) -> Thrown {
        let mut message = prefix.into_bytes();
        if !previous.message.is_empty() {
            message.extend_from_slice(b": ");
            message.extend_from_slice(previous.message.as_bytes());
        }
        let mut thrown = Thrown::new(UNCAUGHT_THROWABLE, message, 0);
        thrown.previous = Some(Box::new(previous));
        thrown
    }
}

/// `Revolt\EventLoop\UnsupportedFeatureException`.
pub struct UnsupportedFeatureException;

impl UnsupportedFeatureException {
    /// A new `UnsupportedFeatureException` with `message`.
    pub fn with_message(message: impl Into<PhpString>) -> Thrown {
        Thrown::new(UNSUPPORTED_FEATURE_EXCEPTION, message, 0)
    }
}

/// A plain PHP `\Error`.
pub fn error(message: impl Into<PhpString>) -> Thrown {
    Thrown::new("Error", message, 0)
}
