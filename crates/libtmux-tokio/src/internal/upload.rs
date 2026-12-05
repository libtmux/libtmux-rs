use std::io::ErrorKind;

use libtmux_core::driver::buffer_input::{Budget, Chunk};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::ChildStdin;
use tokio::sync::mpsc;

pub(crate) async fn read(source: impl AsyncRead, limit: usize, sender: mpsc::Sender<Chunk>) {
    let mut source = std::pin::pin!(source);
    let mut budget = Budget::new(limit);
    loop {
        let mut scratch = budget.scratch();
        let read = source.read(&mut scratch).await;
        if read
            .as_ref()
            .is_err_and(|error| error.kind() == ErrorKind::Interrupted)
        {
            // An immediately interrupted reader can otherwise starve dispatch.
            tokio::task::yield_now().await;
            continue;
        }
        let chunk = budget.chunk(scratch, read);
        let end = !matches!(chunk, Ok(Some(_)));
        if sender.send(chunk).await.is_err() || end {
            break;
        }
    }
}

pub(crate) async fn write(
    stdin: &mut Option<ChildStdin>,
    input: &mut mpsc::Receiver<Chunk>,
) -> Result<(), libtmux_core::Error> {
    let writer = stdin
        .as_mut()
        .ok_or(libtmux_core::Error::BufferInputWrite {
            kind: ErrorKind::BrokenPipe,
        })?;
    while let Some(message) = input.recv().await {
        let Some(bytes) = message? else {
            drop(stdin.take());
            return Ok(());
        };
        writer
            .write_all(&bytes)
            .await
            .map_err(|error| libtmux_core::Error::BufferInputWrite { kind: error.kind() })?;
    }
    Err(libtmux_core::Error::Cancelled)
}
