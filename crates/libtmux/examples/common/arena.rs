//! Verify a daemon loan from the documentation arena.

use std::{env, ffi::OsString, io, ops::AsyncFnOnce, path::PathBuf};

use libtmux::tokio::{Command, Error, Server, TmuxText};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug)]
struct ReadAndShutdown {
    primary: Box<dyn std::error::Error>,
    shutdown: Error,
}

impl std::fmt::Display for ReadAndShutdown {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "arena read failed ({}) and client shutdown failed ({})",
            self.primary, self.shutdown
        )
    }
}

impl std::error::Error for ReadAndShutdown {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.primary)
    }
}

pub(super) struct Loan {
    artifact: &'static str,
    socket: PathBuf,
    tmux: OsString,
}

fn required(name: &str) -> io::Result<OsString> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| io::Error::other(format!("arena descriptor requires {name}")))
}

impl Loan {
    pub(super) fn from_env(artifact: &'static str) -> Result<Option<Self>> {
        if env::var_os("LIBTMUX_ARENA_DESCRIPTOR").is_none_or(|value| value.is_empty()) {
            return Ok(None);
        }

        if required("LIBTMUX_ARENA_ARTIFACT")? != artifact {
            return Err(io::Error::other(format!(
                "arena descriptor requires LIBTMUX_ARENA_ARTIFACT={artifact}"
            ))
            .into());
        }
        let socket = PathBuf::from(required("LIBTMUX_SOCKET_PATH")?);
        let tmux = required("LIBTMUX_TMUX_BIN")?;
        let socket = if socket.is_absolute() {
            socket
        } else {
            env::current_dir()?.join(socket)
        };
        Ok(Some(Self {
            artifact,
            socket,
            tmux,
        }))
    }

    async fn evidence(&self, server: &Server, server_pid: u32) -> Result<serde_json::Value> {
        let socket = self
            .socket
            .to_str()
            .ok_or_else(|| io::Error::other("arena socket path is not UTF-8"))?;
        let reply = server
            .cmd(
                Command::new("display-message")
                    .arg("-p")
                    .arg("#{socket_path}"),
            )
            .await?;
        let live_socket = reply.stdout_utf8()?.strip_suffix('\n');
        if !reply.success() || live_socket != Some(socket) {
            return Err(io::Error::other("arena server answered from a different socket").into());
        }
        let challenge = server
            .typed_global_option("@libtmux_arena_challenge")
            .await?
            .map(TmuxText::from)
            .filter(|value| !value.as_bytes().is_empty())
            .ok_or_else(|| io::Error::other("arena challenge is missing"))?;
        Ok(serde_json::json!({
            "artifact": self.artifact,
            "challenge": challenge.as_str()?,
            "schema": 1,
            "server_pid": server_pid,
            "socket_path": live_socket,
        }))
    }

    pub(super) async fn run(
        self,
        read: impl AsyncFnOnce(&Server) -> std::result::Result<(), Error>,
    ) -> Result<()> {
        let server = Server::builder()
            .socket_path(&self.socket)
            .tmux_executable(&self.tmux)
            .build()?;
        let result = async {
            let generation = server.generation().await?;
            let proof = self.evidence(&server, generation.pid()).await?;
            read(&server).await?;
            server.require_generation(generation).await?;
            Ok::<_, Box<dyn std::error::Error>>(proof)
        }
        .await;
        let proof = after_shutdown(result, server.shutdown().await)?;
        println!("LIBTMUX_ARENA_EVIDENCE={proof}");
        Ok(())
    }
}

fn after_shutdown<T>(result: Result<T>, shutdown: std::result::Result<(), Error>) -> Result<T> {
    match (result, shutdown) {
        (result, Ok(())) => result,
        (Ok(_), Err(shutdown)) => Err(shutdown.into()),
        (Err(primary), Err(shutdown)) => Err(Box::new(ReadAndShutdown { primary, shutdown })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_both_failures() {
        let failure = after_shutdown::<()>(
            Err(io::Error::other("reader refused").into()),
            Err(Error::ShutdownPending),
        )
        .expect_err("the reader and its shutdown failed");
        let both = failure
            .downcast_ref::<ReadAndShutdown>()
            .expect("the error retains both failures");
        assert_eq!(both.primary.to_string(), "reader refused");
        assert!(matches!(both.shutdown, Error::ShutdownPending));
    }
}
