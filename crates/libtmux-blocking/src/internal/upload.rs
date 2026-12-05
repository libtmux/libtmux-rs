use std::io::{ErrorKind, Read, Write as _};
use std::process::ChildStdin;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};

use libtmux_core::Error;
use libtmux_core::driver::buffer_input::{Budget, Chunk};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

use crate::ActiveRequest;

pub(crate) struct Source<'a> {
    reader: &'a mut dyn Read,
    budget: Budget,
}

impl<'a> Source<'a> {
    pub(crate) fn new(reader: &'a mut dyn Read, limit: usize) -> Self {
        Self {
            reader,
            budget: Budget::new(limit),
        }
    }

    pub(crate) fn send(mut self, sender: &SyncSender<Chunk>, request: &ActiveRequest) {
        while !request.is_late() && !request.is_cancelled() {
            let mut scratch = self.budget.scratch();
            let read = self.reader.read(&mut scratch);
            if read
                .as_ref()
                .is_err_and(|error| error.kind() == ErrorKind::Interrupted)
            {
                continue;
            }
            let chunk = self.budget.chunk(scratch, read);
            let end = !matches!(chunk, Ok(Some(_)));
            if sender.send(chunk).is_err() || end {
                break;
            }
        }
    }
}

pub(crate) struct Sink {
    input: Receiver<Chunk>,
    chunk: Vec<u8>,
    written: usize,
    broken_pipe: bool,
}

impl Sink {
    pub(crate) fn new(input: Receiver<Chunk>) -> Self {
        Self {
            input,
            chunk: Vec::new(),
            written: 0,
            broken_pipe: false,
        }
    }

    pub(crate) fn setup(stdin: Option<&ChildStdin>) -> Result<(), Error> {
        let stdin = stdin.ok_or(Error::BufferInputWrite {
            kind: ErrorKind::BrokenPipe,
        })?;
        fcntl_getfl(stdin)
            .and_then(|flags| fcntl_setfl(stdin, flags | OFlags::NONBLOCK))
            .map_err(|error| Error::BufferInputWrite {
                kind: std::io::Error::from(error).kind(),
            })
    }

    pub(crate) fn has_pending_bytes(&self) -> bool {
        !self.broken_pipe && self.written < self.chunk.len()
    }

    pub(crate) fn progress(&mut self, stdin: &mut Option<ChildStdin>) -> Result<(), Error> {
        if self.broken_pipe {
            return Ok(());
        }
        let Some(writer) = stdin.as_mut() else {
            return Ok(());
        };
        if !self.has_pending_bytes() {
            match self.input.try_recv() {
                Ok(Ok(Some(bytes))) => {
                    self.chunk = bytes;
                    self.written = 0;
                }
                Ok(Ok(None)) => {
                    drop(stdin.take());
                    return Ok(());
                }
                Ok(Err(error)) => return Err(error),
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err(Error::Cancelled),
            }
        }
        match writer.write(&self.chunk[self.written..]) {
            Ok(0) => {
                return Err(Error::BufferInputWrite {
                    kind: ErrorKind::WriteZero,
                });
            }
            Ok(count) => self.written += count,
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(error) if error.kind() == ErrorKind::BrokenPipe => {
                // The command's exit status supplies a native refusal when available.
                self.broken_pipe = true;
            }
            Err(error) => return Err(Error::BufferInputWrite { kind: error.kind() }),
        }
        Ok(())
    }
}
