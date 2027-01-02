//! An unofficial Rust port of
//! [revolt/event-loop](https://github.com/revoltphp/event-loop) 1.1.0: an event
//! loop with timers, streams, signals and callbacks that can suspend.
//!
//! ```
//! use php2rs_compatibility_tools::value::Value;
//! use php2rs_revolt_event_loop::EventLoop;
//!
//! let suspension = EventLoop::get_suspension();
//! EventLoop::delay(0.1, move |_id| suspension.resume(Value::from("done")))?;
//! // The loop runs until the callback of the timer resumes this function.
//! assert_eq!(suspension.suspend()?, Value::from("done"));
//! # Ok::<(), php2rs_compatibility_tools::value::Thrown>(())
//! ```
//!
//! The [list of differences from PHP][differences] is in the repository.
//!
//! [differences]: https://github.com/php2rust/revolt--event-loop-rs/blob/main/crates/event-loop/docs/differences.md
//!
//! The loop runs on the current thread: [`EventLoop`] is the static facade
//! of upstream's `Revolt\EventLoop`, over one [`Driver`] per thread. Callbacks
//! receive their identifier (and the stream or the signal) and return
//! `Result<(), Thrown>`, PHP's "returns normally or throws". The driver is
//! upstream's `StreamSelectDriver` on `poll(2)` (rustix), with signals
//! delivered through signal-hook's self-pipe.
//!
//! As in PHP, callbacks run in a fiber with its own stack. So a callback can
//! suspend at any depth ([`Suspension::suspend`]), and the loop runs the
//! others. The loop's own state is kept between runs as upstream's loop fiber
//! keeps it, so a suspension of `{main}` that is resumed from a callback
//! returns at the same point.
//!
//! Upstream: none

mod callback_type;
mod driver;
mod driver_factory;
mod error;
mod event_loop;
mod fiber;
mod fiber_local;
mod suspension;
mod timer_queue;
mod tracing_driver;

pub use callback_type::CallbackType;
pub use driver::{CallbackResult, Driver};
pub use error::{
    INVALID_CALLBACK_ERROR, InvalidCallbackError, UNCAUGHT_THROWABLE,
    UNSUPPORTED_FEATURE_EXCEPTION, UncaughtThrowable, UnsupportedFeatureException,
    describe_closure,
};
pub use event_loop::EventLoop;
pub use fiber_local::FiberLocal;
pub use suspension::Suspension;
#[doc(hidden)]
pub use timer_queue::TimerQueue;
pub use tracing_driver::TracingDriver;
