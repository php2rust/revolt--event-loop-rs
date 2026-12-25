# Event loop

A port of `revolt/event-loop` 1.1.0 (`93999a4f`), the PHP event loop. MIT;
source and tests copyright Revolt (Aaron Piotrowski, Cees-Jan Kiewiet,
Christian Lück, Niklas Keller, and contributors). Unofficial, not affiliated
with or endorsed by the Revolt project.

```rust
use php2rs_compatibility_tools::value::Value;
use php2rs_revolt_event_loop::EventLoop;

let suspension = EventLoop::get_suspension();
EventLoop::delay(0.1, move |_id| suspension.resume(Value::from("done")))?;
assert_eq!(Value::from("done"), suspension.suspend()?);
# Ok::<(), php2rs_compatibility_tools::value::Thrown>(())
```

Callbacks return `Result<(), Thrown>`, which is PHP's "returns or throws". An
exception that no error handler takes makes `run()` or `suspend()` return a
`Revolt\EventLoop\UncaughtThrowable`, with the exception as its previous one.

| Contract | Source | Evidence |
|---|---|---|
| `EventLoop` | `src/EventLoop.php`, `src/EventLoop/DriverFactory.php` | `event_loop_test.rs`, and all the other tests |
| `Driver` | `src/EventLoop/Internal/AbstractDriver.php`, `src/EventLoop/Driver/StreamSelectDriver.php` | `driver/driver_test.rs` |
| `TracingDriver` | `src/EventLoop/Driver/TracingDriver.php` | `driver/driver_test.rs`, `driver/tracing_driver_test.rs` |
| `Suspension` of `{main}` | `src/EventLoop/Internal/DriverSuspension.php` | `event_loop_test.rs` |
| `FiberLocal` | `src/EventLoop/FiberLocal.php` | `fiber_local_test.rs` |
| the timer queue | `src/EventLoop/Internal/TimerQueue.php` | `driver/timer_queue_test.rs` |
| the exceptions | `src/EventLoop/*Error.php`, `*Exception.php`, `*Throwable.php` | through all the tests |

Upstream has 467 tests (each driver class with its inherited tests). 151 are
ported. The other 316 are for drivers of PHP extensions, or need PHP fibers;
`parity/revolt/event-loop.tsv` has the reason for each one.

The differences from PHP, with their reasons and tests, are in
[differences.md](differences.md).
