//! Rust port of [revolt/event-loop](https://github.com/revoltphp/event-loop),
//! for one thread and without fibers.
//!
//! Upstream: none
//!
//! The loop runs on the current thread: [`EventLoop`] is the static facade
//! of upstream's `Revolt\EventLoop`, over one [`Driver`] per thread. Callbacks
//! receive their identifier (and the stream or the signal) and return
//! `Result<(), Thrown>`, PHP's "returns normally or throws". The driver is
//! upstream's `StreamSelectDriver` on `poll(2)` (rustix), with signals
//! delivered through signal-hook's self-pipe.
//!
//! PHP runs each callback in a fiber; Rust has no fibers, so a callback runs
//! on the stack of [`EventLoop::run`] or [`Suspension::suspend`]. The loop's
//! own state is kept between runs as upstream's loop fiber keeps it, so a
//! suspension of `{main}` that is resumed from a callback returns at the same
//! point. A suspension created inside a callback cannot suspend.

mod callback_type;
mod driver;
mod driver_factory;
mod error;
mod event_loop;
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
