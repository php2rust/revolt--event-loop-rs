//! Makes the driver of a thread.
//!
//! Upstream: revolt/event-loop src/EventLoop/DriverFactory.php

use std::env;

use crate::driver::Driver;
use crate::tracing_driver::TracingDriver;

/// `DriverFactory::create()`: the one driver this port has, with traces when
/// `REVOLT_DRIVER_DEBUG_TRACE` is set. `REVOLT_DRIVER` has no effect.
pub fn create() -> Driver {
    let driver = Driver::new();
    // PHP takes "" and "0" for false.
    if env::var_os("REVOLT_DRIVER_DEBUG_TRACE")
        .is_some_and(|value| !value.is_empty() && value != "0")
    {
        return TracingDriver::new(driver).into();
    }
    driver
}
