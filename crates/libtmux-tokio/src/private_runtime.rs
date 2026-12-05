use crate::Error;

pub(crate) async fn run<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(operation).await.map_err(|_| {
        Error::from(libtmux_core::Error::PrivateServerIo {
            operation: "supervise",
            source: std::io::Error::other("private tmux task stopped"),
        })
    })?
}
