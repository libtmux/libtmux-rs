use std::sync::mpsc;
use std::task::Poll;
use std::time::{Duration, Instant};

use libtmux_core::{PaneId, PaneKey, TmuxText};

use super::{
    ControlError, ControlEvents, ControlFault, ControlNotice, ControlSender, Event, INTERVAL,
    PaneOutputEnd,
};
use crate::{ObjectError as Error, Server};

/// The result of a bounded wait for pane output.
///
/// # Examples
///
/// ```no_run
/// use libtmux_blocking::control::{PaneOutput, PaneOutputRead};
/// use std::time::Duration;
/// # fn read(output: &mut PaneOutput) -> Result<(), libtmux_blocking::Error> {
/// match output.next_chunk_timeout(Duration::from_millis(200))? {
///     PaneOutputRead::Chunk(bytes) => println!("{} bytes", bytes.len()),
///     PaneOutputRead::TimedOut => println!("still waiting"),
///     PaneOutputRead::Ended => println!("pane stream ended"),
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaneOutputRead {
    /// The next bytes from the pane, in the order tmux delivered them.
    Chunk(Vec<u8>),
    /// The wait expired. The stream is ready for another read.
    TimedOut,
    /// The stream is exhausted.
    Ended,
}

/// Exact byte chunks from one pane's private, bounded control connection.
///
/// Gaps are nonterminal. A checked pane departure or connection failure follows
/// queued bytes as one terminal error; subsequent iteration is exhausted.
/// A pane can leave and return between membership checks without detection.
///
/// # Examples
///
/// ```no_run
/// use std::io::Write as _;
/// use libtmux_blocking::control::PaneOutput;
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
    pub(crate) fn new(pane: PaneId, events: ControlEvents, sender: ControlSender) -> Self {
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

    pub(crate) fn with_capture(mut self, server: Server, key: PaneKey) -> Self {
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

    fn poll_chunk(&mut self) -> Poll<Option<Result<Vec<u8>, Error>>> {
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
        for _ in 0..64 {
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
            if let Poll::Ready(result) = self.poll_chunk() {
                return result;
            }
            self.events.shared.wait(INTERVAL);
        }
    }

    /// Wait for one chunk for up to `timeout`. A zero duration checks buffered output once.
    ///
    /// A timeout leaves the stream open. Queued bytes, gaps and the terminal
    /// error follow the same order as [`Self::next_chunk`].
    ///
    /// # Errors
    ///
    /// Returns the stream's next gap or terminal error. After a terminal error,
    /// subsequent reads return [`PaneOutputRead::Ended`].
    ///
    pub fn next_chunk_timeout(&mut self, timeout: Duration) -> Result<PaneOutputRead, Error> {
        let started = Instant::now();
        loop {
            match self.poll_chunk() {
                Poll::Ready(Some(chunk)) => return chunk.map(PaneOutputRead::Chunk),
                Poll::Ready(None) => return Ok(PaneOutputRead::Ended),
                Poll::Pending => {}
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Ok(PaneOutputRead::TimedOut);
            }
            self.events.shared.wait(remaining.min(INTERVAL));
            if started.elapsed() >= timeout {
                return Ok(PaneOutputRead::TimedOut);
            }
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
            match self.poll_chunk() {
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
    use crate::control::tests::ProtocolFixture;

    #[test]
    fn a_membership_failure_drains_buffered_output() {
        let fixture = ProtocolFixture::new("ordinary");
        let (sender, events) = fixture
            .attach(crate::control::ControlLimits::default())
            .split();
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
            crate::IdParseError::new('%'),
        )))
        .unwrap();
        output.narrow = Some(receive);
        let first = output.next_chunk_timeout(Duration::ZERO);
        assert!(
            matches!(&first, Ok(PaneOutputRead::Chunk(bytes)) if bytes == b"before-watch-error"),
            "first item: {first:?}"
        );
        assert!(matches!(
            output.next_chunk_timeout(Duration::from_secs(1)),
            Err(Error::UnreadableFormatValue { .. })
        ));
        assert_eq!(
            output.next_chunk_timeout(Duration::ZERO).unwrap(),
            PaneOutputRead::Ended
        );
        assert!(output.next_chunk().is_none());
        output.shutdown().unwrap();
    }
}
