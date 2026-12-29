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
| `Suspension` of `{main}` and of a callback | `src/EventLoop/Internal/DriverSuspension.php` | `event_loop_test.rs`, `fiber_test.rs` |
| `FiberLocal` | `src/EventLoop/FiberLocal.php` | `fiber_local_test.rs`, `fiber_test.rs` |
| the timer queue | `src/EventLoop/Internal/TimerQueue.php` | `driver/timer_queue_test.rs` |
| the exceptions | `src/EventLoop/*Error.php`, `*Exception.php`, `*Throwable.php` | through all the tests |

Upstream has 467 tests (each driver class with its inherited tests). 163 are
ported. The other 304 are for drivers of PHP extensions, use a `\Fiber` object
directly, or need the cycle collector of PHP;
`parity/revolt/event-loop.tsv` has the reason for each one.

## Callbacks that suspend

```rust
use php2rs_compatibility_tools::value::Value;
use php2rs_revolt_event_loop::EventLoop;

EventLoop::defer(|_id| {
    let suspension = EventLoop::get_suspension();
    EventLoop::delay(0.1, move |_id| suspension.resume(Value::from("done")))?;
    // The loop runs other callbacks here.
    assert_eq!(Value::from("done"), suspension.suspend()?);
    Ok(())
});
EventLoop::run()?;
# Ok::<(), php2rs_compatibility_tools::value::Thrown>(())
```

Each fiber has a stack of 2 MiB. The system gives memory to it only for the
pages that it uses. Do not hold a lock or a `RefCell` borrow while a callback
suspends: other callbacks run then.

The fibers were compared on December 29, 2026:

| Choice | For | Against |
|---|---|---|
| [`generator`](https://crates.io/crates/generator) (MIT or Apache) | a fiber can suspend from any depth without `unsafe` code here; Linux, macOS and Windows; maintained | no WebAssembly |
| [`corosensei`](https://crates.io/crates/corosensei) (MIT or Apache) | small and well examined | only the first function of the coroutine can suspend it without `unsafe` code |
| `async` callbacks | only the language | each function between the callback and `suspend()` must be `async`, so ported PHP code changes its form |
| A thread for each callback | only the standard library | each closure must be `Send` |

The differences from PHP, with their reasons and tests, are in
[differences.md](differences.md).
