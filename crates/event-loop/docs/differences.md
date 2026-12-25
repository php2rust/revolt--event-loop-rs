# Differences from PHP

This is the complete list of the known differences between `php2rs-revolt-event-loop` and
`revolt/event-loop` 1.1.0. Each one has its reason, and the test that fixes the behaviour
of the port. "Types" in the last column means that the compiler enforces it.

Review: on 2026-12-26 the number of assertions of each ported test was compared with the
PHP test, and each test with fewer assertions was read next to it. Not yet approved by the owner.

| No. | In PHP | In this port | Reason | Test |
|---|---|---|---|---|
| 1 | A callback runs in a fiber, so it can suspend and continue later. | A callback runs on the stack of `run()`. `suspend()` of a suspension from a callback returns an `Error`. Only `{main}` can suspend. | Rust has no fibers ([issue 4](https://github.com/php2rust/revolt--event-loop-rs/issues/4)). | `event_loop_test.rs` |
| 2 | The loop uses the drivers of ext-ev, ext-event, ext-uv or `Io\Poll` when they are there. `REVOLT_DRIVER` selects one. | There is one driver, `StreamSelectDriver`, optionally in a `TracingDriver`. `REVOLT_DRIVER` has no effect. | The other drivers wrap PHP extensions. | Types |
| 3 | A process has one loop. | Each thread has its own loop. A callback runs on the thread that made it. | A PHP process has one thread. | `driver_test.rs` |
| 4 | `getDriver()` gives the driver, and `Driver` is an interface. | The driver is reached only through `EventLoop`, which also has `is_running()`, `stop()` and `dump()`. There is no `getHandle()` and no `__debugInfo()`; the `Debug` output of `Driver` has the same data. | The loop borrows the driver only between callbacks. | Types |
| 5 | A callback returns nothing. Another value gives an `InvalidCallbackError`. It throws exceptions. | A callback returns `Result<(), Thrown>`. The compiler refuses another value. | Rust has no exceptions. | Types |
| 6 | `queue()` passes its extra arguments to the closure. | The closure captures its values. | Rust closures own what they capture. | `testMicrotaskExecutionDoesNotKeepReferenceToArgs` |
| 7 | A stream that is closed while the loop watches it gives an error or stays silent. | The loop owns the stream until the callback is cancelled, so the program cannot close it before. | Ownership replaces the check. | Types |
| 8 | `stream_select()` fails for a file descriptor above 1023. | There is no such limit. | The driver uses `poll(2)`. | None |
| 9 | `setErrorHandler()` returns nothing, and `getErrorHandler()` returns the closure. | Both return a text: the description of the previous or current handler. | The loop owns the handler, so it cannot give it away. | `testErrorHandlerCapturesUncaughtException` |
| 10 | Messages name a closure by its PHP name, file and line. | They have the Rust type name of the closure, and the file and line where it was given to the loop. | Rust closures have no name. | `testLoopException` |
| 11 | The error for a loop that ends while `{main}` is suspended lists the stack of each suspended fiber. | The message has no such list. | There are no suspended fibers. | `event_loop_test.rs` |
| 12 | On Windows, stream callbacks work. Signal callbacks give an `UnsupportedFeatureException`. | On Windows, `on_readable()` and `on_writable()` do not exist. Signal callbacks give the same exception as in PHP. | The port uses Unix file descriptors. | Types |
| 13 | The traces of `TracingDriver` are the PHP call stack. | They are the Rust call stack, in the same format. Lines have a file and line only when the program has debug information; the first line always has them. The trace of a callback that the loop itself cancels, because it runs once, has one line. | The Rust standard library supplies the stack. | `tracing_driver_test.rs` |
| 14 | `FiberLocal` has one value for each fiber. | It has one value for `{main}` and one for the running callback. The type must be `Clone`, because `get()` returns a copy. | Only one callback runs at a time. | `fiber_local_test.rs` |
| 15 | When the last callback of a signal goes, `pcntl_signal()` restores the default action. It removes all other handlers. | The default action comes back, but other handlers in the program, made with `signal-hook`, also run. A real-time signal stays ignored. | `signal-hook` keeps its handler installed. | `a_signal_has_its_default_action_after_the_last_callback` |
| 16 | There is no equal event. | If a callback panics and the program catches the panic outside `run()`, that thread's loop cannot run again. | A panic is a programming error, not a PHP exception. | None |
