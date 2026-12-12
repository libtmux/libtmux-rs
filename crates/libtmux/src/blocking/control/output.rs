use std::sync::mpsc;
use std::task::Poll;
use std::time::{Duration, Instant};

use libtmux_core::{PaneId, PaneKey, TmuxText};

use super::{
    ControlError, ControlEvents, ControlFault, ControlNotice, ControlSender, Event, INTERVAL,
    PaneOutputEnd,
};
use crate::blocking::{ObjectError as Error, Server};

/// A chunk, timeout or end of iteration from [`PaneOutput::next_chunk_timeout`].
///
/// # Examples
///
/// ```no_run
/// use libtmux::blocking::control::{PaneOutput, PaneRead};
/// use std::time::Duration;
/// # fn read(output: &mut PaneOutput) -> Result<(), libtmux::Error> {
/// match output.next_chunk_timeout(Duration::from_millis(50))? {
///     PaneRead::Chunk(bytes) => println!("{} bytes", bytes.len()),
///     PaneRead::TimedOut => println!("Check again after the next update"),
///     PaneRead::Finished => println!("Stream ended"),
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Eq, PartialEq)]
pub enum PaneRead {
    /// Bytes from the pane.
    Chunk(Vec<u8>),
    /// No chunk arrived in time. The same reader can resume.
    TimedOut,
    /// The reader already delivered the terminal error.
    Finished,
}

/// Exact byte chunks from one pane's private, bounded control connection.
///
/// Iteration blocks while the pane is silent. Use [`Self::next_chunk_timeout`]
/// to regain control between reads without closing the connection.
///
/// Gaps are nonterminal. A checked pane departure or connection failure follows
/// queued bytes as one terminal error; subsequent iteration is exhausted.
/// A pane can leave and return between membership checks without detection.
///
/// # Examples
///
/// ```no_run
/// use std::io::Write as _;
/// use libtmux::blocking::control::PaneOutput;
/// # fn example(mut output: PaneOutput) -> Result<(), Box<dyn std::error::Error>> {
/// for chunk in output.by_ref() {
///     std::io::stdout().write_all(&chunk?)?;
/// }
/// output.shutdown()?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct PaneOutput {
    pane: PaneId,
    events: ControlEvents,
    sender: ControlSender,
    closed: bool,
    ending: Option<PaneOutputEnd>,
    primary: Option<Error>,
    narrow: Option<mpsc::Receiver<Result<Option<PaneOutputEnd>, Error>>>,
    dirty: bool,
    capture: Option<(Server, PaneKey)>,
}

impl PaneOutput {
    pub(in crate::blocking) fn new(
        pane: PaneId,
        events: ControlEvents,
        sender: ControlSender,
    ) -> Self {
        Self {
            pane,
            events,
            sender,
            closed: false,
            ending: None,
            primary: None,
            narrow: None,
            dirty: false,
            capture: None,
        }
    }

    pub(in crate::blocking) fn with_capture(mut self, server: Server, key: PaneKey) -> Self {
        self.capture = Some((server, key));
        self
    }

    /// The exact pane this iterator watches.
    #[must_use]
    pub const fn pane(&self) -> &PaneId {
        &self.pane
    }

    /// The sender controlling this iterator's private connection.
    #[must_use]
    pub const fn sender(&self) -> &ControlSender {
        &self.sender
    }

    fn check_membership(&mut self) {
        if self.narrow.is_some() {
            self.dirty = true;
            return;
        }
        let sender = self.sender.clone();
        let pane = self.pane.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("libtmux pane membership".into())
            .spawn(move || {
                let _ = tx.send(sender.watch_pane(&pane));
            }) {
            Ok(_) => self.narrow = Some(rx),
            Err(error) => self.end_with_error(Error::control_mode(error)),
        }
    }

    fn end(&mut self, cause: PaneOutputEnd) {
        if self.ending.is_none() {
            self.ending = Some(cause);
            self.events
                .shared
                .stop
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn end_with_error(&mut self, error: Error) {
        if self.primary.is_none() {
            self.primary = Some(error);
        }
        self.end(PaneOutputEnd::ConnectionEnded);
    }

    fn terminal(&mut self, error: Option<ControlError>) -> Poll<Option<Result<Vec<u8>, Error>>> {
        self.closed = true;
        let cause = self.ending.unwrap_or(PaneOutputEnd::ConnectionEnded);
        let result = if let Some(primary) = self.primary.take() {
            match error {
                Some(error) => error.after(primary),
                _ => primary,
            }
        } else {
            match error {
                Some(error)
                    if !error.is_cleanup_pending()
                        && error.cleanup_errors().is_none()
                        && matches!(
                            error.fault(),
                            Some(ControlFault::Closed | ControlFault::Disconnected)
                        ) =>
                {
                    Error::PaneOutputEnded { cause }
                }
                Some(error) => error.into(),
                None => Error::PaneOutputEnded { cause },
            }
        };
        Poll::Ready(Some(Err(result)))
    }

    fn poll_chunk(&mut self, notices: usize) -> Poll<Option<Result<Vec<u8>, Error>>> {
        if self.closed {
            return Poll::Ready(None);
        }
        if let Some(receiver) = self.narrow.take() {
            match receiver.try_recv() {
                Ok(Ok(None)) => {
                    if std::mem::take(&mut self.dirty) {
                        self.check_membership();
                    }
                }
                Ok(Ok(Some(cause))) => self.end(cause),
                Ok(Err(_)) if self.sender.is_closed() => self.end(PaneOutputEnd::ConnectionEnded),
                Ok(Err(error)) => self.end_with_error(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.end_with_error(Error::control_mode_closed());
                }
                Err(mpsc::TryRecvError::Empty) => self.narrow = Some(receiver),
            }
        }
        for _ in 0..notices {
            match self.events.try_notice() {
                Some(Ok(Some(ControlNotice::Event(
                    Event::Output { pane, bytes } | Event::ExtendedOutput { pane, bytes, .. },
                )))) if pane == self.pane => return Poll::Ready(Some(Ok(bytes))),
                Some(Ok(Some(ControlNotice::Event(Event::Paused { pane }))))
                    if pane == self.pane =>
                {
                    return Poll::Ready(Some(Err(Error::ControlGap {
                        dropped: 0,
                        included_pause: true,
                    })));
                }
                Some(Ok(Some(ControlNotice::Gap {
                    dropped,
                    included_pause,
                }))) => {
                    if self.ending.is_none() {
                        self.check_membership();
                    }
                    return Poll::Ready(Some(Err(Error::ControlGap {
                        dropped,
                        included_pause,
                    })));
                }
                Some(Ok(Some(ControlNotice::Event(Event::Exit { .. })))) => {
                    self.end(PaneOutputEnd::ConnectionEnded);
                }
                Some(Ok(Some(ControlNotice::Event(event)))) => {
                    if self.ending.is_none()
                        && (event.may_have_added_a_pane()
                            || matches!(
                                event,
                                Event::WindowPaneChanged { .. }
                                    | Event::SessionWindowChanged { .. }
                                    | Event::WindowClosed { .. }
                                    | Event::UnlinkedWindowClosed { .. }
                            ))
                    {
                        self.check_membership();
                    }
                }
                Some(Ok(Some(_))) => {}
                Some(Err(error)) => return self.terminal(Some(error)),
                Some(Ok(None)) => return self.terminal(None),
                None => return Poll::Pending,
            }
        }
        Poll::Pending
    }

    /// Return one byte chunk, nonterminal gap or terminal failure.
    pub fn next_chunk(&mut self) -> Option<Result<Vec<u8>, Error>> {
        loop {
            if let Poll::Ready(result) = self.poll_chunk(64) {
                return result;
            }
            self.events.wait_for_notice(INTERVAL);
        }
    }

    /// Wait up to `within` for one byte chunk.
    ///
    /// First check the notices already queued, even for [`Duration::ZERO`].
    /// Zero never waits for new output. Later notices from other panes do
    /// not restart the clock. After [`PaneRead::TimedOut`], resume with
    /// this method or [`Self::next_chunk`] on the same reader.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ControlGap`] on lost output. Reading can continue
    /// after a gap. A terminal error is delivered once, followed by
    /// [`PaneRead::Finished`] on every subsequent read.
    pub fn next_chunk_timeout(&mut self, within: Duration) -> Result<PaneRead, Error> {
        let start = Instant::now();
        // Honor buffered output even with a zero budget. Check the clock
        // between later arrivals so other panes cannot extend the wait.
        let mut notices = self.events.shared.lock().ready_notices();
        loop {
            if let Poll::Ready(result) = self.poll_chunk(notices) {
                return result
                    .transpose()
                    .map(|bytes| bytes.map_or(PaneRead::Finished, PaneRead::Chunk));
            }
            let remaining = within.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Ok(PaneRead::TimedOut);
            }
            self.events.wait_for_notice(remaining.min(INTERVAL));
            notices = 1;
        }
    }

    /// Pass a bounded batch of buffered chunks to `on_output`, then capture.
    ///
    /// The grid may overlap those chunks or later output; it does not establish
    /// continuity. Chunks already passed to the callback remain consumed.
    ///
    /// # Errors
    ///
    /// Returns a stream gap, terminal failure, unbound key or capture failure.
    pub fn snapshot(&mut self, mut on_output: impl FnMut(&[u8])) -> Result<Vec<TmuxText>, Error> {
        let limits = self.events.shared.limits;
        let mut collected = 0usize;
        for _ in 0..limits.max_events {
            if collected >= limits.max_event_bytes {
                break;
            }
            match self.poll_chunk(64) {
                Poll::Ready(Some(Ok(bytes))) => {
                    collected = collected.saturating_add(bytes.len());
                    on_output(&bytes);
                }
                Poll::Ready(Some(Err(error))) => return Err(error),
                Poll::Ready(None) | Poll::Pending => break,
            }
        }
        let Some((server, key)) = &self.capture else {
            return Err(Error::control_mode_unrepresentable());
        };
        let bytes = server.capture(key)?;
        Ok(bytes
            .strip_suffix(b"\n")
            .unwrap_or(&bytes)
            .split(|byte| *byte == b'\n')
            .map(TmuxText::from_bytes)
            .collect())
    }

    /// Close the private connection and return its retained cleanup result.
    ///
    /// # Errors
    ///
    /// Returns an undelivered connection or cleanup error. Cleanup may still be
    /// pending when its allowance expires.
    pub fn shutdown(self) -> Result<(), Error> {
        self.events.shutdown()
    }
}

impl Iterator for PaneOutput {
    type Item = Result<Vec<u8>, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        self.next_chunk()
    }
}

impl std::iter::FusedIterator for PaneOutput {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocking::control::ControlLimits;
    use crate::blocking::control::tests::ProtocolFixture;

    #[test]
    fn poll_finds_queued_bytes_after_unrelated_events() {
        let fixture = ProtocolFixture::new("ordinary");
        let (sender, events) = fixture.attach(ControlLimits::default()).split();
        events.shared.lock().tracker.discard_notices();
        let mut output = PaneOutput::new("%3".parse().unwrap(), events, sender);
        assert_eq!(
            output.next_chunk_timeout(Duration::ZERO).unwrap(),
            PaneRead::TimedOut
        );
        for within in [Duration::ZERO, Duration::from_nanos(1)] {
            {
                let mut state = output.events.shared.lock();
                state
                    .tracker
                    .feed(&b"%output %4 other\n".repeat(64))
                    .unwrap();
                state
                    .tracker
                    .feed(b"%output %3 later\\200\n%pause %3\n%continue %3\n%output %3 last\n")
                    .unwrap();
            }
            assert_eq!(
                output.next_chunk_timeout(within).unwrap(),
                PaneRead::Chunk(b"later\x80".to_vec())
            );
            assert!(matches!(
                output.next_chunk_timeout(within),
                Err(Error::ControlGap {
                    dropped: 0,
                    included_pause: true
                })
            ));
            assert_eq!(
                output.next_chunk_timeout(within).unwrap(),
                PaneRead::Chunk(b"last".to_vec())
            );
        }
        output.shutdown().unwrap();
    }

    #[test]
    fn unrelated_notices_cannot_restart_a_timed_read() {
        let fixture = ProtocolFixture::new("ordinary");
        let (sender, events) = fixture.attach(ControlLimits::default()).split();
        let shared = std::sync::Arc::clone(&events.shared);
        shared.lock().tracker.discard_notices();
        let mut output = PaneOutput::new("%3".parse().unwrap(), events, sender);
        let stopper = output.sender().clone();
        let reader = std::thread::spawn(move || {
            let result = output.next_chunk_timeout(Duration::from_millis(20));
            (result, output)
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !reader.is_finished() && Instant::now() < deadline {
            let mut state = shared.lock();
            if state.tracker.pending_notices() == 0 {
                state.tracker.feed(b"%output %4 unrelated\n").unwrap();
                shared.changed.notify_all();
            }
            drop(state);
            std::thread::yield_now();
        }
        if !reader.is_finished() {
            stopper.shutdown().unwrap();
        }
        let (result, mut output) = reader.join().unwrap();
        assert_eq!(result.unwrap(), PaneRead::TimedOut);
        shared.lock().tracker.feed(b"%output %3 after\n").unwrap();
        assert_eq!(
            output.next_chunk_timeout(Duration::ZERO).unwrap(),
            PaneRead::Chunk(b"after".to_vec())
        );
        output.shutdown().unwrap();
    }

    #[test]
    fn poll_finds_a_gap_or_terminal_error_after_a_full_queue() {
        let fixture = ProtocolFixture::new("ordinary");
        for (max_events, overflow) in [(64, true), (128, false), (0, true)] {
            let limits = ControlLimits {
                max_events,
                ..ControlLimits::default()
            };
            let (sender, events) = fixture.attach(limits).split();
            let mut output = PaneOutput::new("%3".parse().unwrap(), events, sender);
            {
                let mut state = output.events.shared.lock();
                state.tracker.discard_notices();
                state
                    .tracker
                    .feed(&b"%output %4 other\n".repeat(max_events))
                    .unwrap();
                if overflow {
                    state.tracker.feed(b"%output %3 lost\n").unwrap();
                }
            }
            output.sender().shutdown().unwrap();
            if overflow {
                assert!(matches!(
                    output.next_chunk_timeout(Duration::ZERO),
                    Err(Error::ControlGap {
                        dropped: 1,
                        included_pause: false
                    })
                ));
            }
            assert!(matches!(
                output.next_chunk_timeout(Duration::ZERO),
                Err(Error::PaneOutputEnded { .. })
            ));
            assert_eq!(
                output.next_chunk_timeout(Duration::ZERO).unwrap(),
                PaneRead::Finished
            );
            assert!(output.next().is_none());
            output.shutdown().unwrap();
        }
    }

    #[test]
    fn a_membership_failure_drains_buffered_output() {
        let fixture = ProtocolFixture::new("ordinary");
        let (sender, events) = fixture.attach(ControlLimits::default()).split();
        {
            let mut state = events.shared.lock();
            state.tracker.discard_notices();
            state
                .tracker
                .feed(b"%output %3 before-watch-error\n")
                .unwrap();
        }
        let mut output = PaneOutput::new("%3".parse().unwrap(), events, sender);
        let (send, receive) = mpsc::channel();
        send.send(Err(Error::from_unreadable_format_value(
            "#{pane_id}",
            crate::blocking::IdParseError::new('%'),
        )))
        .unwrap();
        output.narrow = Some(receive);
        let first = output.next_chunk();
        assert!(
            matches!(&first, Some(Ok(bytes)) if bytes == b"before-watch-error"),
            "first item: {first:?}"
        );
        assert!(matches!(
            output.next_chunk(),
            Some(Err(Error::UnreadableFormatValue { .. }))
        ));
        assert!(output.next_chunk().is_none());
        output.shutdown().unwrap();
    }
}
