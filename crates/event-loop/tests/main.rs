//! Upstream: none
//!
//! The upstream test suite, one module per test file.

#![expect(
    non_snake_case,
    reason = "test functions keep the PHPUnit method names"
)]
#![expect(clippy::unwrap_used, reason = "test helpers unwrap, as the tests may")]

mod driver;
#[cfg(unix)]
mod event_loop_test;
mod fiber_local_test;
mod fiber_test;
mod support;
