//! What waiting on a pane costs, measured against real tmux.
//!
//! ```console
//! $ cargo bench -p libtmux --features tokio,test-support,control-mode --bench waits
//! ```
//!
//! Two lanes answer the same question, so the gap between them is a number
//! rather than an argument. `polled` is [`libtmux::tokio::Pane::wait_for_text`],
//! which captures on an interval and is what a default build gets.
//! `streamed` is [`libtmux::tokio::Pane::stream_output`], the control-mode `%output`
//! doorbell, timed with its connection already open — the optimistic case for
//! it, because opening one costs a client attach that polling never pays.
//!
//! `flood` is the case the two paths were expected to diverge on: output
//! arriving faster than either can read it.

// Helpers outside a test function are not covered by clippy.toml's
// in-test exemptions, and these files have them.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "benchmark setup asserts tmux fixture preconditions"
)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, criterion_main};
use libtmux::tokio::control::PaneOutput;
use libtmux::tokio::test::TestServer;
use libtmux::tokio::{ControlLimits, Pane, PaneWait};

/// How long a wait is given before it is called a failure rather than a
/// measurement. Generous: a sample that times out is a broken bench, not a
/// slow one.
const CEILING: Duration = Duration::from_secs(20);

/// Distinguishes one dispatch from the next, so no wait can be answered by an
/// earlier iteration's output still in the scrollback.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// A command to dispatch and the needle that only its *output* contains.
///
/// tmux echoes what is typed into the pane, so a needle appearing in the
/// command matches on the way in. `printf 'RDY-%s\n' 7` shows `RDY-%s`
/// echoed and `RDY-7` printed, and only the second is waited for.
fn dispatch() -> (String, String) {
    let tag = NEXT.fetch_add(1, Ordering::Relaxed);
    (format!("printf 'RDY-%s\\n' {tag}"), format!("RDY-{tag}"))
}

/// Whether `haystack` holds `needle`, which `[u8]` does not answer itself.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// One tmux server holding one shell pane to dispatch into.
struct Fixture {
    guard: TestServer,
    pane: Pane,
}

async fn build() -> Fixture {
    let guard = TestServer::builder().start().await.expect("tmux starts");
    let receipt = guard
        .server()
        .new_session("waits")
        .await
        .expect("a session");
    let session = guard
        .server()
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");
    let pane = session.panes().await.expect("panes").remove(0);

    Fixture { guard, pane }
}

/// Dispatch a marker and poll the pane until it arrives.
async fn polled(pane: &Pane) -> Duration {
    let (command, needle) = dispatch();

    let started = Instant::now();
    pane.send_line(command).await.expect("keys are sent");
    let outcome = pane
        .wait_for_text(&needle, CEILING)
        .await
        .expect("waiting is not an error");
    let waited = started.elapsed();

    assert_eq!(outcome, PaneWait::Arrived, "the marker was printed");
    waited
}

/// The command that floods a pane with `lines` lines, and the marker printed
/// after the last of them.
///
/// The marker is what makes this a flood measurement rather than a race with
/// the echo: waiting for `200000` would match the `seq 1 200000` tmux echoes
/// before the shell has printed anything at all.
fn flood(lines: usize) -> (String, String) {
    let (print_marker, needle) = dispatch();
    let command = format!("seq 1 {lines} && {print_marker}");
    assert!(
        !command.contains(&needle),
        "echoing the command would satisfy the flood wait"
    );
    (command, needle)
}

/// Print `lines` lines and poll until the marker after the last of them.
async fn flooded(pane: &Pane, lines: usize) -> Duration {
    let (command, needle) = flood(lines);

    let started = Instant::now();
    pane.send_line(command).await.expect("keys are sent");
    let outcome = pane
        .wait_for_text(&needle, CEILING)
        .await
        .expect("waiting is not an error");
    let waited = started.elapsed();

    assert_eq!(
        outcome,
        PaneWait::Arrived,
        "the flood ended with its marker"
    );
    waited
}

/// Time input dispatch and delivery of its printed marker on the open stream.
async fn streamed(pane: &Pane, output: &mut PaneOutput, sample: (String, String)) -> Duration {
    let (command, needle) = sample;
    let started = Instant::now();

    // The shell can print while send-keys is still waiting for its reply.
    let marker = async {
        let mut tail = Vec::new();
        while let Some(chunk) = output.next_chunk().await {
            tail.extend_from_slice(&chunk?);
            if contains(&tail, needle.as_bytes()) {
                return Ok(());
            }
            let keep = needle.len().saturating_sub(1);
            tail.drain(..tail.len().saturating_sub(keep));
        }
        panic!("the stream ended before the marker arrived");
    };
    tokio::try_join!(pane.send_line(command), marker).expect("dispatch and pane output succeed");
    started.elapsed()
}

fn waits(criterion: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");

    let fixture = runtime.block_on(build());
    let pane = &fixture.pane;
    let report = runtime
        .block_on(fixture.guard.server().format(None, "tmux #{version}"))
        .expect("daemon release");
    let mut report = report.as_bytes().to_vec();
    report.push(b'\n');
    let eligible = libtmux::tokio::TmuxVersion::parse_output(&report)
        .expect("daemon release parses")
        .has_behavior(&libtmux::tokio::since::CONTROL_ACQUISITION);

    let mut group = criterion.benchmark_group("marker");
    // Every sample dispatches a command into a real shell, so the default
    // sample count would spend minutes measuring the same round trip.
    group
        .sample_size(20)
        .measurement_time(Duration::from_secs(20));

    group.bench_function("polled", |bench| {
        bench
            .to_async(&runtime)
            .iter_custom(|iterations| async move {
                let mut total = Duration::ZERO;
                for _ in 0..iterations {
                    total += polled(pane).await;
                }
                total
            });
    });

    // Each streamed batch gets its own subscription. Close it before polling
    // the same pane again. Attachment and shutdown are outside the timed span.
    if eligible {
        group.bench_function("streamed", |bench| {
            bench
                .to_async(&runtime)
                .iter_custom(|iterations| async move {
                    let mut output = subscribe(pane, ControlLimits::default()).await;
                    let mut total = Duration::ZERO;
                    for _ in 0..iterations {
                        total += bounded_sample(streamed(pane, &mut output, dispatch())).await;
                    }
                    unsubscribe(output).await;
                    total
                });
        });
    }
    group.finish();

    let mut group = criterion.benchmark_group("flood");
    // A sample here prints tens of thousands of lines. Ten of them is already
    // half a minute of tmux writing to a pane.
    group
        .sample_size(10)
        .measurement_time(Duration::from_secs(30));

    for lines in [20_000_usize, 200_000] {
        group.bench_with_input(BenchmarkId::new("polled", lines), &lines, |bench, lines| {
            let lines = *lines;
            bench
                .to_async(&runtime)
                .iter_custom(move |iterations| async move {
                    let mut total = Duration::ZERO;
                    for _ in 0..iterations {
                        total += flooded(pane, lines).await;
                    }
                    total
                });
        });

        if eligible {
            group.bench_with_input(
                BenchmarkId::new("streamed", lines),
                &lines,
                |bench, lines| {
                    let lines = *lines;
                    bench
                        .to_async(&runtime)
                        .iter_custom(move |iterations| async move {
                            let mut output = subscribe(pane, flood_limits(lines)).await;
                            let mut total = Duration::ZERO;
                            for _ in 0..iterations {
                                total +=
                                    bounded_sample(streamed(pane, &mut output, flood(lines))).await;
                            }
                            unsubscribe(output).await;
                            total
                        });
                },
            );
        }
    }

    group.finish();

    runtime
        .block_on(fixture.guard.shutdown())
        .expect("tmux fixture shuts down");
}

/// Retain one complete flood even if tmux splits its output into single bytes.
fn flood_limits(lines: usize) -> ControlLimits {
    // Each decimal line ends in CRLF. Allow another KiB for the echoed
    // command, marker, prompt and session notices.
    let payload = lines * (lines.to_string().len() + 2) + 1024;
    // A one-byte %output record includes a pane ID and up to four escape bytes.
    ControlLimits::default()
        .max_events(payload)
        .max_event_bytes(payload * 32)
}

/// Open a doorbell on the pane for the batch about to be timed.
async fn subscribe(pane: &Pane, limits: ControlLimits) -> PaneOutput {
    pane.stream_output_with_limits(limits)
        .await
        .expect("a control connection")
}

/// Close it, so no lane runs beside a subscription nobody is draining.
async fn unsubscribe(output: PaneOutput) {
    output
        .shutdown()
        .await
        .expect("the control connection closes");
}

/// Apply the same wait budget to each streamed marker sample.
async fn bounded_sample(wait: impl Future<Output = Duration>) -> Duration {
    tokio::time::timeout(CEILING, wait)
        .await
        .expect("input acknowledgement or marker did not arrive before the deadline")
}

/// Register the group. Generated by the macro, so it is documented here.
mod generated {
    criterion::criterion_group!(benches, super::waits);
}

use generated::benches;
criterion_main!(benches);
