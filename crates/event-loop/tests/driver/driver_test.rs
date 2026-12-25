//! Upstream: revolt/event-loop test/Driver/DriverTest.php test/Driver/StreamSelectDriverTest.php test/Driver/TracingDriverTest.php
//!
//! `DriverTest` runs once per driver: here `StreamSelectDriver`, and
//! `TracingDriver` around it. Each test thread starts with its own driver,
//! as `setUp()` makes one per test.

use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::process::{self, Command};
use std::time::{Duration, Instant};
use std::{env, thread};

use php2rs_revolt_event_loop::{
    CallbackResult, Driver, EventLoop, INVALID_CALLBACK_ERROR, InvalidCallbackError, TracingDriver,
    UNCAUGHT_THROWABLE, UncaughtThrowable,
};
use rstest::rstest;
use rustix::net::{self as net, AddressFamily, SocketFlags, SocketType};
use rustix::time::{ClockId, clock_gettime};
use signal_hook::consts::{SIGUSR1, SIGUSR2};

use crate::support::{echo, exception, kill, output, previous, shared, signals, start};

/// `\PHP_INT_MAX` passed as a float.
const PHP_INT_MAX_AS_FLOAT: f64 = 9_223_372_036_854_775_807.0;

/// `static function () {}`.
#[expect(clippy::unnecessary_wraps, reason = "the signature of a callback")]
const fn noop(_: &str) -> CallbackResult {
    Ok(())
}

/// `createSocketPair()`.
fn socket_pair() -> (UnixStream, UnixStream) {
    UnixStream::pair().unwrap()
}

/// The driver classes of `getFactory()`.
#[derive(Clone, Copy, Debug)]
enum DriverClass {
    StreamSelect,
    Tracing,
}

impl DriverClass {
    /// `setUp()`.
    fn set_up(self) {
        match self {
            Self::StreamSelect => EventLoop::set_driver(Driver::new()),
            Self::Tracing => EventLoop::set_driver(TracingDriver::new(Driver::new())),
        }
        .unwrap();
    }
}

/// The registration methods of `provideRegistrationArgs()`.
#[derive(Clone, Copy, Debug)]
enum Registration {
    Defer,
    Delay,
    Repeat,
    OnWritable,
    OnReadable,
    OnSignal,
}

impl Registration {
    /// `$loop->{$type}(...$args)`.
    fn register(self) -> String {
        match self {
            Self::Defer => EventLoop::defer(noop),
            Self::Delay => EventLoop::delay(0.005, noop).unwrap(),
            Self::Repeat => EventLoop::repeat(0.005, noop).unwrap(),
            Self::OnWritable => EventLoop::on_writable(io::stdout(), |_, _| Ok(())),
            Self::OnReadable => EventLoop::on_readable(io::stdin(), |_, _| Ok(())),
            Self::OnSignal => EventLoop::on_signal(SIGUSR1, |_, _| Ok(())).unwrap(),
        }
    }
}

/// The CPU time of this test's thread, in seconds (upstream: `getrusage()`
/// of the process, which here would count the tests running beside it).
#[expect(
    clippy::cast_precision_loss,
    reason = "seconds as a float, like getrusage()'s sum"
)]
fn cpu_time() -> f64 {
    let time = clock_gettime(ClockId::ThreadCPUTime);
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

#[rstest]
fn testRefusedStreamDoesNotSpin(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    // PHP flags /dev/null as seekable on Linux, while /dev/urandom isn't, and epoll refuses both
    let stream = File::open("/dev/urandom").unwrap();
    let before = cpu_time();
    start(|| {
        // runs once where the stream is reported readable, never where it is not
        let readable_id = EventLoop::on_readable(stream, |callback_id, _| {
            EventLoop::cancel(callback_id);
            Ok(())
        });
        EventLoop::delay(0.5, move |_| {
            EventLoop::cancel(&readable_id);
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    // Idle waiting for half a second costs about a millisecond of CPU, spinning costs a lot more.
    assert!(cpu_time() - before < 0.05);
}

#[rstest]
fn testEmptyRegularFileIsReadable(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let path = env::temp_dir().join(format!("revolt-empty-{}-{driver:?}", process::id()));
    let file = File::create(&path).unwrap();
    let invoked = shared(Cell::new(false));
    EventLoop::on_readable(file, |callback_id, _| {
        invoked.set(true);
        EventLoop::cancel(callback_id);
        Ok(())
    });
    let guard_id = EventLoop::delay(0.5, |_| {
        EventLoop::stop();
        Ok(())
    })
    .unwrap();
    let result = EventLoop::run();
    EventLoop::cancel(&guard_id);
    fs::remove_file(&path).unwrap();
    result.unwrap();
    assert!(invoked.get());
}

#[rstest]
fn testCorrectTimeoutIfBlockingBeforeActivate(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let start_time = shared(Cell::new(None::<Instant>));
    let invoked = shared(Cell::new(None::<Instant>));
    start(|| {
        EventLoop::defer(|_| {
            start_time.set(Some(Instant::now()));
            EventLoop::delay(1.0, |_| {
                invoked.set(Some(Instant::now()));
                Ok(())
            })?;
            thread::sleep(Duration::from_millis(500));
            Ok(())
        });
    })
    .unwrap();
    let elapsed = invoked.get().unwrap() - start_time.get().unwrap();
    // The tolerance is for timers firing slightly early, see the test below.
    assert!(elapsed.as_secs_f64() >= 0.995);
    // Counting from the activation after blocking would take 1.5 seconds. The margin to that
    // leaves room for runners that oversleep, which CI runners on macOS do.
    assert!(elapsed.as_secs_f64() < 1.25);
}

#[rstest]
fn testCorrectTimeoutIfBlockingBeforeDelay(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let start_time = shared(Cell::new(None::<Instant>));
    let invoked = shared(Cell::new(None::<Instant>));
    start(|| {
        start_time.set(Some(Instant::now()));
        thread::sleep(Duration::from_millis(500));
        EventLoop::delay(1.0, |_| {
            invoked.set(Some(Instant::now()));
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    let elapsed = invoked.get().unwrap() - start_time.get().unwrap();
    // Counting from the tick start before blocking would take only 1 second.
    assert!(elapsed.as_secs_f64() >= 1.495);
    assert!(elapsed.as_secs_f64() < 1.75);
}

#[rstest]
fn testLoopTerminatesWithOnlyUnreferencedCallbacks(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let end = shared(Cell::new(false));
    start(|| {
        EventLoop::unreference(&EventLoop::on_readable(io::stdin(), |_, _| Ok(())));
        let w = EventLoop::delay(10.0, noop).unwrap();
        EventLoop::defer(move |_| {
            EventLoop::cancel(&w);
            Ok(())
        });
        end.set(true);
    })
    .unwrap();
    assert!(end.get());
}

#[rstest]
fn testCallbackUnrefRerefRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::defer(|_| {
            invoked.set(true);
            Ok(())
        });
        EventLoop::unreference(&callback_id);
        EventLoop::unreference(&callback_id);
        EventLoop::reference(&callback_id).unwrap();
    })
    .unwrap();
    assert!(invoked.get());
}

#[rstest]
fn testDeferCallbackUnrefRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::defer(|_| {
            invoked.set(true);
            Ok(())
        });
        EventLoop::unreference(&callback_id);
    })
    .unwrap();
    assert!(!invoked.get());
}

#[rstest]
fn testDelayCallbackUnrefRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::delay(2.0, |_| {
            invoked.set(true);
            Ok(())
        })
        .unwrap();
        EventLoop::unreference(&callback_id);
        EventLoop::unreference(&callback_id);
    })
    .unwrap();
    assert!(!invoked.get());
}

#[rstest]
fn testRepeatCallbackUnrefRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::repeat(2.0, |_| {
            invoked.set(true);
            Ok(())
        })
        .unwrap();
        EventLoop::unreference(&callback_id);
    })
    .unwrap();
    assert!(!invoked.get());
}

#[rstest]
fn testOnReadableCallbackUnrefRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::on_readable(io::stdin(), |_, _| {
            invoked.set(true);
            Ok(())
        });
        EventLoop::unreference(&callback_id);
    })
    .unwrap();
    assert!(!invoked.get());
}

#[rstest]
fn testOnWritableCallbackKeepAliveRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::on_writable(io::stdout(), |_, _| {
            invoked.set(true);
            Ok(())
        });
        EventLoop::unreference(&callback_id);
    })
    .unwrap();
    assert!(!invoked.get());
}

#[rstest]
fn testOnSignalCallbackKeepAliveRunResult(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    let invoked = shared(Cell::new(false));
    let callback_id = shared(RefCell::new(String::new()));
    start(|| {
        *callback_id.borrow_mut() = EventLoop::on_signal(SIGUSR1, |_, _| Ok(())).unwrap();
        EventLoop::unreference(
            &EventLoop::delay(0.01, |_| {
                invoked.set(true);
                EventLoop::unreference(&callback_id.borrow());
                Ok(())
            })
            .unwrap(),
        );
    })
    .unwrap();
    assert!(invoked.get());
    EventLoop::cancel(&callback_id.borrow());
}

#[rstest]
fn testUnreferencedDeferredCallbackStillExecutes(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = EventLoop::defer(|_| {
            invoked.set(true);
            Ok(())
        });
        EventLoop::unreference(&callback_id);
        // just to keep loop running
        EventLoop::defer(noop);
    })
    .unwrap();
    assert!(invoked.get());
}

#[rstest]
fn testLoopDoesNotBlockOnNegativeTimerExpiration(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        EventLoop::delay(0.001, |_| {
            invoked.set(true);
            Ok(())
        })
        .unwrap();
        thread::sleep(Duration::from_millis(10));
    })
    .unwrap();
    assert!(invoked.get());
}

#[rstest]
fn testDisabledDeferReenableInSubsequentTick(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    start(|| {
        let callback_id = EventLoop::defer(|_| {
            echo(3);
            Ok(())
        });
        EventLoop::disable(&callback_id);
        EventLoop::defer(move |_| {
            EventLoop::enable(&callback_id)?;
            echo(2);
            Ok(())
        });
        echo(1);
    })
    .unwrap();
    assert_eq!("123", output());
}

#[rstest]
#[case::defer(Registration::Defer)]
#[case::delay(Registration::Delay)]
#[case::repeat(Registration::Repeat)]
#[case::onWritable(Registration::OnWritable)]
#[case::onReadable(Registration::OnReadable)]
#[case::onSignal(Registration::OnSignal)]
fn testDisableWithConsecutiveCancel(
    #[case] registration: Registration,
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id = registration.register();
        EventLoop::disable(&callback_id);
        EventLoop::defer(move |_| {
            EventLoop::cancel(&callback_id);
            invoked.set(true);
            Ok(())
        });
        assert!(!invoked.get());
    })
    .unwrap();
    assert!(invoked.get());
}

#[rstest]
#[case::defer(Registration::Defer)]
#[case::delay(Registration::Delay)]
#[case::repeat(Registration::Repeat)]
#[case::onWritable(Registration::OnWritable)]
#[case::onReadable(Registration::OnReadable)]
#[case::onSignal(Registration::OnSignal)]
fn testCallbackReferenceInfo(
    #[case] registration: Registration,
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    // being referenced is the default
    let callback_id1 = registration.register();
    assert!(EventLoop::is_referenced(&callback_id1).unwrap());
    assert!(EventLoop::is_enabled(&callback_id1).unwrap());
    // explicitly reference() even though it's the default setting
    let callback_id2 = registration.register();
    EventLoop::reference(&callback_id2).unwrap();
    EventLoop::reference(&callback_id2).unwrap();
    assert!(EventLoop::is_referenced(&callback_id1).unwrap());
    assert!(EventLoop::is_enabled(&callback_id1).unwrap());
    assert!(EventLoop::is_referenced(&callback_id2).unwrap());
    assert!(EventLoop::is_enabled(&callback_id2).unwrap());
    // disabling a referenced callback should decrement the referenced count
    EventLoop::disable(&callback_id2);
    EventLoop::disable(&callback_id2);
    EventLoop::disable(&callback_id2);
    assert!(EventLoop::is_referenced(&callback_id1).unwrap());
    assert!(EventLoop::is_enabled(&callback_id1).unwrap());
    assert!(EventLoop::is_referenced(&callback_id2).unwrap());
    assert!(!EventLoop::is_enabled(&callback_id2).unwrap());
    // enabling a referenced callback should increment the referenced count
    EventLoop::enable(&callback_id2).unwrap();
    EventLoop::enable(&callback_id2).unwrap();
    assert!(EventLoop::is_referenced(&callback_id1).unwrap());
    assert!(EventLoop::is_enabled(&callback_id1).unwrap());
    assert!(EventLoop::is_referenced(&callback_id2).unwrap());
    assert!(EventLoop::is_enabled(&callback_id2).unwrap());
    // cancelling a referenced callback should decrement the referenced count
    EventLoop::cancel(&callback_id2);
    assert!(EventLoop::is_referenced(&callback_id1).unwrap());
    assert!(EventLoop::is_enabled(&callback_id1).unwrap());
    let error = EventLoop::is_referenced(&callback_id2).unwrap_err();
    assert_eq!(INVALID_CALLBACK_ERROR, error.class);
    let error = EventLoop::is_enabled(&callback_id2).unwrap_err();
    assert_eq!(INVALID_CALLBACK_ERROR, error.class);
    // unreference() should just increment unreferenced count
    let callback_id2 = registration.register();
    EventLoop::unreference(&callback_id2);
    assert!(!EventLoop::is_referenced(&callback_id2).unwrap());
    assert!(EventLoop::is_enabled(&callback_id2).unwrap());
    EventLoop::cancel(&callback_id1);
    EventLoop::cancel(&callback_id2);
}

#[rstest]
#[case::defer(Registration::Defer)]
#[case::delay(Registration::Delay)]
#[case::repeat(Registration::Repeat)]
#[case::onWritable(Registration::OnWritable)]
#[case::onReadable(Registration::OnReadable)]
#[case::onSignal(Registration::OnSignal)]
fn testCallbackRegistrationAndCancellationInfo(
    #[case] registration: Registration,
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    let callback_id = registration.register();
    // invoke enable() on active callback to ensure it has no side effects
    EventLoop::enable(&callback_id).unwrap();
    // invoke disable() twice to ensure it has no side effects
    EventLoop::disable(&callback_id);
    EventLoop::disable(&callback_id);
    assert!(!EventLoop::is_enabled(&callback_id).unwrap());
    EventLoop::cancel(&callback_id);
    assert!(!EventLoop::get_identifiers().contains(&callback_id));
    let callback_id = registration.register();
    assert!(EventLoop::get_identifiers().contains(&callback_id));
    EventLoop::cancel(&callback_id);
}

/// `$f(...$args)`: a callback that cancels itself and echoes its next two
/// arguments, the tick and the order within the tick.
fn order(args: &[u8]) -> impl FnMut(&str) -> CallbackResult + 'static {
    let mut args = args.to_vec();
    move |callback_id| {
        assert!(!args.is_empty(), "Callback called too often");
        EventLoop::cancel(callback_id);
        let first = args.remove(0);
        let second = args.remove(0);
        echo(format!("{first}{second} "));
        Ok(())
    }
}

/// `$f(...$args)` for a stream callback.
fn order_stream(args: &[u8]) -> impl FnMut(&str, &io::Stdout) -> CallbackResult + 'static {
    let mut f = order(args);
    move |callback_id, _| f(callback_id)
}

/// The first number of each tuple indicates the tick in which the callback is supposed to execute,
/// the second digit indicates the order within the tick.
#[rstest]
fn testExecutionOrderGuarantees(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let stdout = io::stdout;
    start(|| {
        // Wrap in extra defer, so driver creation time doesn't count for timers, as timers are driver creation
        // relative instead of last tick relative before first tick.
        EventLoop::defer(move |_| {
            EventLoop::on_writable(stdout(), order_stream(&[0, 5]));
            let writ1 = EventLoop::on_writable(stdout(), order_stream(&[0, 5]));
            let writ2 = EventLoop::on_writable(stdout(), order_stream(&[0, 5]));
            EventLoop::delay(0.0, order(&[0, 5]))?;
            let del1 = EventLoop::delay(0.0, order(&[0, 5]))?;
            let del2 = EventLoop::delay(0.0, order(&[0, 5]))?;
            let del3 = EventLoop::delay(0.0, order(&[]))?;
            let del4 = EventLoop::delay(0.0, order(&[1, 3]))?;
            let del5 = EventLoop::delay(0.0, order(&[2, 0]))?;
            let disabled = del5.clone();
            EventLoop::defer(move |_| {
                EventLoop::disable(&disabled);
                Ok(())
            });
            EventLoop::cancel(&del3);
            EventLoop::disable(&del1);
            EventLoop::disable(&del2);
            let writ3 = EventLoop::on_writable(stdout(), order_stream(&[]));
            EventLoop::cancel(&writ3);
            EventLoop::disable(&writ1);
            EventLoop::disable(&writ2);
            EventLoop::enable(&writ1)?;
            let writ4 = EventLoop::on_writable(stdout(), order_stream(&[1, 3]));
            EventLoop::on_writable(stdout(), order_stream(&[0, 5]));
            EventLoop::enable(&writ2)?;
            EventLoop::disable(&writ4);
            EventLoop::defer(move |_| {
                EventLoop::enable(&writ4)?;
                EventLoop::on_writable(stdout(), order_stream(&[1, 3]));
                Ok(())
            });
            EventLoop::enable(&del1)?;
            EventLoop::delay(0.0, order(&[0, 5]))?;
            EventLoop::enable(&del2)?;
            EventLoop::disable(&del4);
            EventLoop::defer(move |_| {
                EventLoop::enable(&del4)?;
                EventLoop::on_writable(stdout(), order_stream(&[1, 3]));
                Ok(())
            });
            EventLoop::delay(1.0, order(&[4, 1]))?;
            EventLoop::delay(0.6, order(&[3, 0]))?;
            EventLoop::delay(0.5, order(&[2, 1]))?;
            EventLoop::repeat(0.5, order(&[2, 1]))?;
            let rep1 = EventLoop::repeat(0.25, order(&[2, 1]))?;
            EventLoop::disable(&rep1);
            EventLoop::delay(0.5, order(&[2, 1]))?;
            EventLoop::enable(&rep1)?;
            EventLoop::defer(order(&[0, 1]));
            let def1 = EventLoop::defer(order(&[0, 3]));
            let def2 = EventLoop::defer(order(&[1, 1]));
            let def3 = EventLoop::defer(order(&[]));
            EventLoop::defer(order(&[0, 2]));
            EventLoop::disable(&def1);
            EventLoop::cancel(&def3);
            EventLoop::enable(&def1)?;
            let enabled = def2.clone();
            EventLoop::defer(move |_| {
                let mut tick = order(&[0, 4]);
                tick("invalid")?;
                EventLoop::defer(order(&[1, 0]));
                EventLoop::enable(&enabled)?;
                EventLoop::defer(order(&[1, 2]));
                let del5 = del5.clone();
                EventLoop::defer(move |_| {
                    EventLoop::enable(&del5)?;
                    EventLoop::defer(|_| {
                        // to have delays of 0.5 and 0.6 run at the same tick (but not 0.15)
                        thread::sleep(Duration::from_millis(700));
                        EventLoop::defer(|_| {
                            EventLoop::defer(order(&[4, 0]));
                            Ok(())
                        });
                        Ok(())
                    });
                    Ok(())
                });
                Ok(())
            });
            EventLoop::disable(&def2);
            Ok(())
        });
    })
    .unwrap();
    let expected = format!(
        "01 02 03 04 {}10 11 12 {}20 {}30 40 41 ",
        "05 ".repeat(8),
        "13 ".repeat(4),
        "21 ".repeat(4)
    );
    assert_eq!(expected, output());
}

/// `$f($i)` of `testSignalExecutionOrder()`.
fn signal_order(i: &'static str) -> impl FnMut(&str, i32) -> CallbackResult + 'static {
    move |callback_id, _| {
        EventLoop::cancel(callback_id);
        echo(i);
        Ok(())
    }
}

#[rstest]
fn testSignalExecutionOrder(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    start(|| {
        EventLoop::defer(|callback_id| {
            EventLoop::cancel(callback_id);
            echo(1);
            Ok(())
        });
        let sig0 = EventLoop::on_signal(SIGUSR1, signal_order("2")).unwrap();
        let sig1 = EventLoop::on_signal(SIGUSR1, signal_order("2")).unwrap();
        let sig2 = EventLoop::on_signal(SIGUSR1, signal_order("2")).unwrap();
        let sig3 =
            EventLoop::on_signal(SIGUSR1, signal_order(" FAIL - MUST NOT BE CALLED ")).unwrap();
        EventLoop::disable(&sig1);
        let sig4 = EventLoop::on_signal(SIGUSR1, signal_order("2")).unwrap();
        EventLoop::disable(&sig2);
        EventLoop::enable(&sig1).unwrap();
        EventLoop::cancel(&sig3);
        let sig5 = EventLoop::on_signal(SIGUSR1, signal_order("2")).unwrap();
        let all = [sig0, sig1, sig2.clone(), sig3, sig4, sig5];
        EventLoop::defer(move |_| {
            EventLoop::enable(&sig2)?;
            let all = all.clone();
            EventLoop::delay(0.001, move |_| {
                kill(SIGUSR1);
                let all = all.clone();
                EventLoop::delay(0.001, move |_| {
                    for id in &all {
                        EventLoop::cancel(id);
                    }
                    Ok(())
                })?;
                Ok(())
            })?;
            Ok(())
        });
    })
    .unwrap();
    assert_eq!("122222", output());
}

#[rstest]
fn testExceptionOnEnableNonexistentCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = EventLoop::enable("nonexistent").unwrap_err();
    assert_eq!(INVALID_CALLBACK_ERROR, error.class);
    assert_eq!(
        Some(&b"nonexistent"[..]),
        InvalidCallbackError::callback_id(&error)
    );
}

#[rstest]
fn testSuccessOnDisableNonexistentCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    EventLoop::disable("nonexistent");
}

#[rstest]
fn testSuccessOnCancelNonexistentCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    EventLoop::cancel("nonexistent");
}

#[rstest]
fn testExceptionOnReferenceNonexistentCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = EventLoop::reference("nonexistent").unwrap_err();
    assert_eq!(INVALID_CALLBACK_ERROR, error.class);
    assert_eq!(
        Some(&b"nonexistent"[..]),
        InvalidCallbackError::callback_id(&error)
    );
}

#[rstest]
fn testSuccessOnUnreferenceNonexistentCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    EventLoop::unreference("nonexistent");
}

#[rstest]
fn testInvalidityOnDefer(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = start(|| {
        EventLoop::defer(|callback_id| EventLoop::enable(callback_id).map(drop));
    })
    .unwrap_err();
    assert_eq!(UNCAUGHT_THROWABLE, error.class);
    assert_eq!(INVALID_CALLBACK_ERROR, previous(&error).class);
}

#[rstest]
fn testInvalidityOnDelay(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = start(|| {
        EventLoop::delay(0.0, |callback_id| EventLoop::enable(callback_id).map(drop)).unwrap();
    })
    .unwrap_err();
    assert_eq!(UNCAUGHT_THROWABLE, error.class);
    assert_eq!(INVALID_CALLBACK_ERROR, previous(&error).class);
}

/// `$f()` of `testEventsNotExecutedInSameTickAsEnabled()`: four callbacks
/// that must never run.
fn never_invoked() -> Vec<String> {
    let fail = |_: &str| -> CallbackResult { panic!("must not be invoked") };
    vec![
        EventLoop::defer(fail),
        EventLoop::delay(0.0, fail).unwrap(),
        EventLoop::repeat(0.0, fail).unwrap(),
        EventLoop::on_writable(io::stdin(), |_, _| panic!("must not be invoked")),
    ]
}

#[rstest]
fn testEventsNotExecutedInSameTickAsEnabled(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    start(|| {
        EventLoop::defer(|_| {
            let callbacks = shared(RefCell::new(Vec::<String>::new()));
            let discallbacks = shared(RefCell::new(Vec::<String>::new()));
            EventLoop::defer(|_| {
                EventLoop::defer(|_| {
                    for callback_id in discallbacks.borrow().iter() {
                        EventLoop::disable(callback_id);
                    }
                    EventLoop::defer(|_| {
                        EventLoop::defer(|_| {
                            for callback_id in discallbacks.borrow().iter() {
                                EventLoop::cancel(callback_id);
                            }
                            Ok(())
                        });
                        for callback_id in discallbacks.borrow().iter() {
                            EventLoop::enable(callback_id)?;
                        }
                        Ok(())
                    });
                    Ok(())
                });
                for callback_id in callbacks.borrow().iter() {
                    EventLoop::cancel(callback_id);
                }
                for callback_id in discallbacks.borrow().iter() {
                    EventLoop::disable(callback_id);
                    EventLoop::enable(callback_id)?;
                }
                Ok(())
            });
            *callbacks.borrow_mut() = never_invoked();
            *discallbacks.borrow_mut() = never_invoked();
            Ok(())
        });
    })
    .unwrap();
}

#[rstest]
fn testEnablingAllowsSubsequentInvocation(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    let callback_id = EventLoop::defer(|_| {
        increment.set(increment.get() + 1);
        Ok(())
    });
    EventLoop::disable(&callback_id);
    EventLoop::delay(0.005, |_| {
        EventLoop::stop();
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert_eq!(0, increment.get());
    EventLoop::enable(&callback_id).unwrap();
    EventLoop::delay(0.005, |_| {
        EventLoop::stop();
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert_eq!(1, increment.get());
}

#[rstest]
fn testUnresolvedEventsAreReenabledOnRunFollowingPreviousStop(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    start(|| {
        EventLoop::defer(|_| {
            EventLoop::stop();
            Ok(())
        });
        EventLoop::run().unwrap();
        EventLoop::defer(|_| {
            EventLoop::delay(0.1, |_| {
                increment.set(increment.get() + 1);
                EventLoop::stop();
                Ok(())
            })?;
            Ok(())
        });
        assert_eq!(0, increment.get());
        thread::sleep(Duration::from_millis(5));
    })
    .unwrap();
    assert_eq!(1, increment.get());
}

#[rstest]
fn testTimerParameterOrder(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let counter = shared(Cell::new(0));
    let count = || {
        counter.set(counter.get() + 1);
        if counter.get() == 3 {
            EventLoop::stop();
        }
    };
    start(|| {
        EventLoop::defer(move |callback_id| {
            assert_ne!("", callback_id);
            count();
            Ok(())
        });
        EventLoop::delay(0.005, move |callback_id| {
            assert_ne!("", callback_id);
            count();
            Ok(())
        })
        .unwrap();
        EventLoop::repeat(0.005, move |callback_id| {
            assert_ne!("", callback_id);
            EventLoop::cancel(callback_id);
            count();
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
}

#[rstest]
fn testStreamParameterOrder(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(0));
    start(|| {
        EventLoop::on_writable(io::stdout(), |callback_id, stream| {
            assert_ne!("", callback_id);
            assert_eq!(io::stdout().as_fd().as_raw_fd(), stream.as_fd().as_raw_fd());
            invoked.set(invoked.get() + 1);
            EventLoop::cancel(callback_id);
            Ok(())
        });
    })
    .unwrap();
    assert_eq!(1, invoked.get());
}

#[rstest]
fn testDisablingPreventsSubsequentInvocation(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    start(|| {
        let callback_id = EventLoop::defer(|_| {
            increment.set(increment.get() + 1);
            Ok(())
        });
        EventLoop::disable(&callback_id);
        EventLoop::delay(0.005, |_| {
            EventLoop::stop();
            Ok(())
        })
        .unwrap();
        assert_eq!(0, increment.get());
    })
    .unwrap();
}

#[rstest]
fn testImmediateExecution(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    start(|| {
        EventLoop::defer(|_| {
            increment.set(increment.get() + 1);
            Ok(())
        });
        EventLoop::defer(|_| {
            EventLoop::stop();
            Ok(())
        });
    })
    .unwrap();
    assert_eq!(1, increment.get());
}

#[rstest]
fn testImmediatelyCallbacksDoNotRecurseInSameTick(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    start(|| {
        EventLoop::defer(|_| {
            increment.set(increment.get() + 1);
            EventLoop::defer(|_| {
                increment.set(increment.get() + 1);
                Ok(())
            });
            Ok(())
        });
        EventLoop::defer(|_| {
            EventLoop::stop();
            Ok(())
        });
    })
    .unwrap();
    assert_eq!(1, increment.get());
}

#[rstest]
fn testRunExecutesEventsUntilExplicitlyStopped(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    start(|| {
        EventLoop::repeat(0.005, |callback_id| {
            increment.set(increment.get() + 1);
            if increment.get() == 10 {
                EventLoop::cancel(callback_id);
            }
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    assert_eq!(10, increment.get());
}

#[rstest]
fn testLoopAllowsExceptionToBubbleUpDuringStart(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = start(|| {
        EventLoop::defer(|_| Err(exception("Exception", "loop error")));
    })
    .unwrap_err();
    assert_eq!(&exception("Exception", "loop error"), previous(&error));
}

#[rstest]
fn testLoopAllowsExceptionToBubbleUpFromRepeatingAlarmDuringStart(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = start(|| {
        EventLoop::repeat(0.001, |_| Err(exception("RuntimeException", "test"))).unwrap();
    })
    .unwrap_err();
    assert_eq!(&exception("RuntimeException", "test"), previous(&error));
}

#[rstest]
fn testErrorHandlerCapturesUncaughtException(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let msg = shared(RefCell::new(String::new()));
    EventLoop::set_error_handler(|_| Ok(()));
    let old_error_handler = EventLoop::get_error_handler();
    let replaced = EventLoop::set_error_handler(|error| {
        *msg.borrow_mut() = error.message.to_string();
        Ok(())
    });
    // Rust closures have no identity: the handlers compare by description.
    assert_eq!(old_error_handler, replaced);
    start(|| {
        EventLoop::defer(|_| Err(exception("Exception", "loop error")));
    })
    .unwrap();
    assert_eq!("loop error", *msg.borrow());
}

#[rstest]
fn testOnErrorFailure(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    EventLoop::set_error_handler(|_| Err(exception("Exception", "errorception")));
    let error = start(|| {
        EventLoop::delay(0.005, |_| Err(exception("Exception", "error"))).unwrap();
    })
    .unwrap_err();
    assert_eq!(&exception("Exception", "errorception"), previous(&error));
}

#[rstest]
fn testLoopException(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = start(|| {
        EventLoop::defer(|_| {
            // force next tick, outside of primary startup tick
            EventLoop::defer(|_| Err(exception("RuntimeException", "test")));
            Ok(())
        });
    })
    .unwrap_err();
    // Upstream's closures are defined in namespace Revolt\EventLoop; these
    // are named by their Rust type.
    assert!(
        error
            .message
            .to_string()
            .starts_with("Uncaught RuntimeException thrown in event loop callback ")
    );
    assert_eq!(&exception("RuntimeException", "test"), previous(&error));
}

#[rstest]
fn testUncaughtThrowableInstanceIsRethrownAsIs(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = UncaughtThrowable::throwing_callback("{closure}", exception("Error", "Test error"));
    let thrown = error.clone();
    EventLoop::queue(move || Err(thrown));
    let caught = EventLoop::get_suspension().suspend().unwrap_err();
    assert_eq!(error, caught);
}

#[rstest]
fn testUncaughtThrowableInstanceIsRethrownAsIsFromErrorHandler(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error =
        UncaughtThrowable::throwing_error_handler("{closure}", exception("Error", "Test error"));
    let thrown = error.clone();
    EventLoop::set_error_handler(move |_| Err(thrown.clone()));
    EventLoop::queue(|| Err(exception("Error", "")));
    let caught = EventLoop::get_suspension().suspend().unwrap_err();
    assert_eq!(error, caught);
}

#[rstest]
fn testOnSignalCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    start(|| {
        EventLoop::delay(0.001, |_| {
            kill(SIGUSR1);
            Ok(())
        })
        .unwrap();
        EventLoop::on_signal(SIGUSR1, |callback_id, _| {
            EventLoop::cancel(callback_id);
            echo("caught SIGUSR1");
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    assert_eq!("caught SIGUSR1", output());
}

#[rstest]
fn testInitiallyDisabledOnSignalCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    start(|| {
        let stop = EventLoop::delay(0.1, |_| {
            echo("ERROR: manual stop");
            EventLoop::stop();
            Ok(())
        })
        .unwrap();
        let callback_id = EventLoop::on_signal(SIGUSR1, move |callback_id, _| {
            echo("caught SIGUSR1");
            EventLoop::disable(&stop);
            EventLoop::disable(callback_id);
            Ok(())
        })
        .unwrap();
        EventLoop::disable(&callback_id);
        EventLoop::delay(0.001, move |_| {
            EventLoop::enable(&callback_id)?;
            EventLoop::delay(0.001, |_| {
                kill(SIGUSR1);
                Ok(())
            })?;
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    assert_eq!("caught SIGUSR1", output());
}

#[rstest]
fn testCancelRemovesCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    start(|| {
        let callback_id =
            EventLoop::delay(0.01, |_| panic!("Callback was not cancelled as expected")).unwrap();
        EventLoop::defer(move |_| {
            EventLoop::cancel(&callback_id);
            invoked.set(true);
            Ok(())
        });
        EventLoop::delay(0.005, |_| {
            EventLoop::stop();
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    assert!(invoked.get());
}

#[rstest]
fn testOnWritable(#[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass) {
    driver.set_up();
    let flag = shared(Cell::new(false));
    start(|| {
        EventLoop::on_writable(io::stdout(), |_, _| {
            flag.set(true);
            EventLoop::stop();
            Ok(())
        });
        EventLoop::delay(0.005, |_| {
            EventLoop::stop();
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    assert!(flag.get());
}

#[rstest]
fn testInitiallyDisabledWrite(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let increment = shared(Cell::new(0));
    start(|| {
        let callback_id = EventLoop::on_writable(io::stdout(), |_, _| {
            increment.set(increment.get() + 1);
            Ok(())
        });
        EventLoop::disable(&callback_id);
        EventLoop::delay(0.005, |_| {
            EventLoop::stop();
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    assert_eq!(0, increment.get());
}

#[rstest]
fn testInitiallyDisabledWriteIsTriggeredOnceEnabled(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    start(|| {
        let callback_id = EventLoop::on_writable(io::stdout(), |_, _| {
            echo(2);
            EventLoop::stop();
            Ok(())
        });
        EventLoop::disable(&callback_id);
        EventLoop::defer(move |_| {
            EventLoop::enable(&callback_id)?;
            echo(1);
            Ok(())
        });
    })
    .unwrap();
    assert_eq!("12", output());
}

#[rstest]
fn testStreamDoesntSwallowExceptions(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let error = start(|| {
        EventLoop::on_writable(io::stdout(), |_, _| Err(exception("RuntimeException", "")));
        EventLoop::delay(0.005, |_| {
            EventLoop::stop();
            Ok(())
        })
        .unwrap();
    })
    .unwrap_err();
    assert_eq!("RuntimeException", previous(&error).class);
}

#[rstest]
fn testReactorRunsUntilNoCallbacksRemain(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let var1 = shared(Cell::new(0));
    let var2 = shared(Cell::new(0));
    start(|| {
        EventLoop::repeat(0.001, |callback_id| {
            var1.set(var1.get() + 1);
            if var1.get() == 3 {
                EventLoop::cancel(callback_id);
            }
            Ok(())
        })
        .unwrap();
        EventLoop::on_writable(io::stdout(), |callback_id, _| {
            var2.set(var2.get() + 1);
            if var2.get() == 4 {
                EventLoop::cancel(callback_id);
            }
            Ok(())
        });
    })
    .unwrap();
    assert_eq!(3, var1.get());
    assert_eq!(4, var2.get());
}

#[rstest]
fn testReactorRunsUntilNoCallbacksRemainWhenStartedDeferred(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let var1 = shared(Cell::new(0));
    let var2 = shared(Cell::new(0));
    start(|| {
        EventLoop::defer(|_| {
            EventLoop::repeat(0.001, |callback_id| {
                var1.set(var1.get() + 1);
                if var1.get() == 3 {
                    EventLoop::cancel(callback_id);
                }
                Ok(())
            })?;
            EventLoop::on_writable(io::stdout(), |callback_id, _| {
                var2.set(var2.get() + 1);
                if var2.get() == 4 {
                    EventLoop::cancel(callback_id);
                }
                Ok(())
            });
            Ok(())
        });
    })
    .unwrap();
    assert_eq!(3, var1.get());
    assert_eq!(4, var2.get());
}

#[rstest]
fn testOptionalCallbackDataPassedOnInvocation(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let callback_data = shared(RefCell::new(Vec::new()));
    start(|| {
        EventLoop::defer(|_| {
            callback_data.borrow_mut().push("defer");
            Ok(())
        });
        EventLoop::delay(0.001, |_| {
            callback_data.borrow_mut().push("delay");
            Ok(())
        })
        .unwrap();
        EventLoop::repeat(0.001, |callback_id| {
            callback_data.borrow_mut().push("repeat");
            EventLoop::cancel(callback_id);
            Ok(())
        })
        .unwrap();
        EventLoop::on_writable(io::stderr(), |callback_id, _| {
            callback_data.borrow_mut().push("onWritable");
            EventLoop::cancel(callback_id);
            Ok(())
        });
    })
    .unwrap();
    for property in ["defer", "delay", "repeat", "onWritable"] {
        assert!(callback_data.borrow().contains(&property));
    }
}

#[rstest]
fn testLoopStopPreventsTimerExecution(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let t = Instant::now();
    start(|| {
        EventLoop::defer(|_| {
            EventLoop::delay(1.0, |_| panic!("Timer was executed despite stopped loop"))?;
            Ok(())
        });
        EventLoop::defer(|_| {
            EventLoop::stop();
            Ok(())
        });
    })
    .unwrap();
    assert!(t.elapsed() < Duration::from_millis(100));
}

#[rstest]
fn testDeferEnabledInNextTick(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let tick = || {
        EventLoop::defer(|_| {
            EventLoop::stop();
            Ok(())
        });
        EventLoop::run().unwrap();
    };
    let invoked = shared(Cell::new(0));
    let callback_id = EventLoop::on_writable(io::stdout(), |_, _| {
        invoked.set(invoked.get() + 1);
        Ok(())
    });
    tick();
    tick();
    tick();
    EventLoop::disable(&callback_id);
    EventLoop::enable(&callback_id).unwrap();
    tick(); // disable + immediate enable after a tick should have no effect either
    assert_eq!(4, invoked.get());
}

#[rstest]
fn testMicrotaskExecutedImmediatelyAfterCallback(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    EventLoop::queue(|| {
        echo(1);
        Ok(())
    });
    start(|| {
        EventLoop::queue(|| {
            echo(2);
            Ok(())
        });
        EventLoop::defer(|_| {
            echo(3);
            EventLoop::defer(|_| {
                echo(4);
                Ok(())
            });
            EventLoop::queue(|| {
                echo(5);
                Ok(())
            });
            EventLoop::queue(|| {
                echo(6);
                Ok(())
            });
            Ok(())
        });
        EventLoop::defer(|_| {
            echo(7);
            Ok(())
        });
        EventLoop::queue(|| {
            echo(8);
            Ok(())
        });
    })
    .unwrap();
    assert_eq!("12835674", output());
}

/// The anonymous class of `testMicrotaskExecutionDoesNotKeepReferenceToArgs()`.
struct PrintsOnDrop;

impl Drop for PrintsOnDrop {
    fn drop(&mut self) {
        echo(2);
    }
}

#[rstest]
fn testMicrotaskExecutionDoesNotKeepReferenceToArgs(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let object = PrintsOnDrop;
    EventLoop::queue(move || {
        echo(1);
        drop(object);
        echo(3);
        Ok(())
    });
    EventLoop::run().unwrap();
    assert_eq!("123", output());
}

#[rstest]
fn testMicrotaskThrowingStillExecutesNextMicrotask(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let thrown = exception("Exception", "");
    let invoked = shared(Cell::new(false));
    let error = start(|| {
        let thrown = thrown.clone();
        EventLoop::queue(move || Err(thrown));
        EventLoop::queue(|| {
            invoked.set(true);
            Ok(())
        });
    })
    .unwrap_err();
    assert_eq!(&thrown, previous(&error));
    start(|| {}).unwrap();
    assert!(invoked.get());
}

#[rstest]
fn testRethrowsFromCallbacks(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let _signals = signals();
    let rethrow = |callback_id: &str| -> CallbackResult {
        EventLoop::cancel(callback_id);
        Err(exception("Exception", "rethrow test"))
    };
    for method in [
        "onReadable",
        "onWritable",
        "defer",
        "delay",
        "repeat",
        "onSignal",
    ] {
        match method {
            "onSignal" => {
                EventLoop::on_signal(SIGUSR1, move |id, _| rethrow(id)).unwrap();
                EventLoop::delay(0.1, |_| {
                    kill(SIGUSR1);
                    Ok(())
                })
                .unwrap();
            }
            "onWritable" => {
                EventLoop::on_writable(io::stdout(), move |id, _| rethrow(id));
            }
            "onReadable" => {
                let (mut left, right) = socket_pair();
                left.write_all(b"trigger readability callback").unwrap();
                EventLoop::on_readable(right, move |id, _| rethrow(id));
            }
            "delay" => {
                EventLoop::delay(0.005, rethrow).unwrap();
            }
            "repeat" => {
                EventLoop::repeat(0.005, rethrow).unwrap();
            }
            _ => {
                EventLoop::defer(rethrow);
            }
        }
        let error = EventLoop::run().expect_err("Didn't throw expected exception.");
        assert_eq!(UNCAUGHT_THROWABLE, error.class);
        assert_eq!("rethrow test", previous(&error).message.to_string());
    }
}

#[rstest]
fn testMultipleCallbacksOnSameDescriptor(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let (sockets0, mut sockets1) = socket_pair();
    sockets1.write_all(b"testing").unwrap();
    let socket = shared(sockets0);
    let invoked = shared(Cell::new(0));
    let callback = |amount: i32| {
        move |callback_id: &str, _: &&UnixStream| {
            invoked.set(invoked.get() + amount);
            EventLoop::disable(callback_id);
            Ok(())
        }
    };
    let callback_id1 = EventLoop::on_readable(socket, callback(1));
    let callback_id2 = EventLoop::on_readable(socket, callback(10));
    let callback_id3 = EventLoop::on_writable(socket, callback(100));
    let callback_id4 = EventLoop::on_writable(socket, callback(1000));
    let (id1, id3) = (callback_id1.clone(), callback_id3.clone());
    EventLoop::defer(move |_| {
        let (id1, id3) = (id1.clone(), id3.clone());
        EventLoop::delay(0.2, move |_| {
            EventLoop::enable(&id1)?;
            EventLoop::enable(&id3)?;
            Ok(())
        })?;
        Ok(())
    });
    EventLoop::run().unwrap();
    assert_eq!(1212, invoked.get());
    EventLoop::enable(&callback_id1).unwrap();
    EventLoop::enable(&callback_id3).unwrap();
    EventLoop::delay(0.1, move |_| {
        EventLoop::enable(&callback_id2)?;
        EventLoop::enable(&callback_id4)?;
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert_eq!(2323, invoked.get());
}

#[rstest]
fn testStreamWritableIfConnectFails(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
    // first verify the operating system actually refuses the connection and no firewall is in place
    let refused = TcpStream::connect_timeout(&address.into(), Duration::from_secs(10));
    assert_eq!(
        io::ErrorKind::ConnectionRefused,
        refused.unwrap_err().kind(),
        "Expected host to refuse connection"
    );
    let connecting = net::socket_with(
        AddressFamily::INET,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    // A non-blocking connect is in progress, or refused at once.
    let _ = net::connect(&connecting, &address);
    let called = shared(Cell::new(0));
    let callback_id = EventLoop::on_writable(connecting, |callback_id, _| {
        called.set(called.get() + 1);
        EventLoop::cancel(callback_id);
        Ok(())
    });
    EventLoop::unreference(
        &EventLoop::delay(10.0, move |_| {
            EventLoop::cancel(&callback_id);
            Ok(())
        })
        .unwrap(),
    );
    EventLoop::run().unwrap();
    assert_eq!(1, called.get());
}

#[rstest]
fn testTimerIntervalCountedWhenNotRunning(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let start_time = shared(Cell::new(None::<Instant>));
    EventLoop::delay(1.0, |_| {
        assert!(start_time.get().unwrap().elapsed() < Duration::from_millis(500));
        Ok(())
    })
    .unwrap();
    // 600ms instead of 500ms to allow for variations in timing.
    thread::sleep(Duration::from_millis(600));
    start_time.set(Some(Instant::now()));
    EventLoop::run().unwrap();
}

#[rstest]
fn testShortTimerDoesNotBlockOtherTimers(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let i = shared(Cell::new(0));
    EventLoop::repeat(0.0, |_| {
        i.set(i.get() + 1);
        assert!(i.get() != 5, "Loop continues with repeat callback");
        thread::sleep(Duration::from_millis(2));
        Ok(())
    })
    .unwrap();
    EventLoop::delay(0.002, |_| {
        EventLoop::stop();
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
}

#[rstest]
fn testTwoShortRepeatTimersWorkAsExpected(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let j = shared(Cell::new(0_i32));
    let k = shared(Cell::new(0_i32));
    for counter in [j, k] {
        let i = shared(Cell::new(0));
        EventLoop::repeat(0.0, move |_| {
            i.set(i.get() + 1);
            if i.get() == 5 {
                EventLoop::stop();
            }
            counter.set(i.get());
            Ok(())
        })
        .unwrap();
    }
    EventLoop::run().unwrap();
    assert!((j.get() - k.get()).abs() < 2);
    assert_ne!(0, j.get());
}

#[rstest]
fn testLargeDelayTimer(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    EventLoop::delay(PHP_INT_MAX_AS_FLOAT, |_| {
        invoked.set(true);
        Ok(())
    })
    .unwrap();
    EventLoop::delay(0.002, |_| {
        EventLoop::stop();
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert!(!invoked.get());
}

#[rstest]
fn testLargeRepeatTimer(
    #[values(DriverClass::StreamSelect, DriverClass::Tracing)] driver: DriverClass,
) {
    driver.set_up();
    let invoked = shared(Cell::new(false));
    EventLoop::repeat(PHP_INT_MAX_AS_FLOAT, |_| {
        invoked.set(true);
        Ok(())
    })
    .unwrap();
    EventLoop::delay(0.002, |_| {
        EventLoop::stop();
        Ok(())
    })
    .unwrap();
    EventLoop::run().unwrap();
    assert!(!invoked.get());
}

#[test]
fn testAsyncSignals() {
    let _signals = signals();
    let invoked = shared(Cell::new(false));
    let callback_id = shared(RefCell::new(String::new()));
    start(|| {
        *callback_id.borrow_mut() = EventLoop::on_signal(SIGUSR1, |_, _| {
            invoked.set(true);
            Ok(())
        })
        .unwrap();
        EventLoop::defer(|_| {
            kill(SIGUSR1);
            // Two defers, because defer is queued in the first tick and signals only after signals have been
            // processed, so the second tick dispatches the signal. At the start of the third tick, we're done!
            EventLoop::defer(|_| {
                EventLoop::defer(|_| {
                    EventLoop::cancel(&callback_id.borrow());
                    Ok(())
                });
                Ok(())
            });
            Ok(())
        });
    })
    .unwrap();
    assert!(invoked.get());
    EventLoop::cancel(&callback_id.borrow());
}

#[test]
fn testSignalDuringStreamSelectIgnored() {
    let _signals = signals();
    let (sockets0, sockets1) = socket_pair();
    let signal_callback_id = shared(RefCell::new(String::new()));
    start(|| {
        let socket_callback_ids = [
            EventLoop::on_readable(sockets0, |_, _| Ok(())),
            EventLoop::on_readable(sockets1, |_, _| Ok(())),
        ];
        *signal_callback_id.borrow_mut() = EventLoop::on_signal(SIGUSR2, move |callback_id, _| {
            EventLoop::cancel(callback_id);
            for socket_callback_id in &socket_callback_ids {
                EventLoop::cancel(socket_callback_id);
            }
            Ok(())
        })
        .unwrap();
        EventLoop::delay(0.1, |_| {
            let pid = process::id();
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(format!("sleep 1; kill -USR2 {pid}"))
                .spawn()
                .unwrap();
            thread::spawn(move || child.wait());
            Ok(())
        })
        .unwrap();
    })
    .unwrap();
    EventLoop::cancel(&signal_callback_id.borrow());
}

/// `pcntl_signal($signal, \SIG_DFL)` of `StreamSelectDriver::deactivate()`:
/// the signal ends the program again. The test runs itself again for this.
/// Not an upstream test.
#[test]
fn a_signal_has_its_default_action_after_the_last_callback() {
    const CHILD: &str = "REVOLT_TEST_RAISE";
    if env::var_os(CHILD).is_some() {
        let ids = [(); 2].map(|()| EventLoop::on_signal(SIGUSR1, |_, _| Ok(())).unwrap());
        EventLoop::defer(move |_| {
            EventLoop::cancel(&ids[0]);
            kill(SIGUSR1);
            println!("still running");
            EventLoop::cancel(&ids[1]);
            kill(SIGUSR1);
            println!("must not be reached");
            Ok(())
        });
        EventLoop::run().unwrap();
        return;
    }
    let output = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "--nocapture",
            "driver::driver_test::a_signal_has_its_default_action_after_the_last_callback",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert_eq!(Some(SIGUSR1), output.status.signal());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("still running"), "{text}");
    assert!(!text.contains("must not be reached"), "{text}");
}
