//! Run a reader on the tmux server lent by the documentation arena.

use std::{env, ffi::OsString, io, ops::AsyncFnOnce, path::PathBuf};

use libtmux_tokio::{Server, TmuxText};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn required(name: &str) -> io::Result<OsString> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            io::Error::other(format!("arena descriptor requires {name}"))
        })
}

fn select_server(artifact: &str) -> Result<(Server, Option<String>)> {
    if env::var_os("LIBTMUX_ARENA_DESCRIPTOR")
        .is_none_or(|value| value.is_empty())
    {
        let server = Server::from_env().or_else(|_| Server::new())?;
        return Ok((server, None));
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
    let server = Server::builder()
        .socket_path(&socket)
        .tmux_executable(tmux)
        .build()?;
    if server.socket_path().as_os_str() != socket.as_os_str() {
        return Err(io::Error::other(
            "arena server resolved a different socket",
        )
        .into());
    }
    let socket = socket
        .into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("arena socket path is not UTF-8"))?;
    Ok((server, Some(socket)))
}

async fn evidence(
    server: &Server,
    artifact: &str,
    socket: &str,
) -> Result<serde_json::Value> {
    let challenge = server
        .typed_global_option("@libtmux_arena_challenge")
        .await?
        .map(TmuxText::from)
        .filter(|value| !value.as_bytes().is_empty())
        .ok_or_else(|| io::Error::other("arena challenge is missing"))?;
    let server_pid = server.generation().await?.pid();
    Ok(serde_json::json!({
        "artifact": artifact,
        "challenge": challenge.as_str()?,
        "schema": 1,
        "server_pid": server_pid,
        "socket_path": socket,
    }))
}

pub(super) async fn run_reader(
    artifact: &str,
    read: impl AsyncFnOnce(&Server) -> Result<()>,
) -> Result<()> {
    let (server, socket) = select_server(artifact)?;
    let result = async {
        read(&server).await?;
        if let Some(socket) = socket {
            return evidence(&server, artifact, &socket).await.map(Some);
        }
        Ok(None)
    }
    .await;
    let shutdown = server.shutdown().await;
    let proof = result?;
    shutdown?;
    if let Some(proof) = proof {
        println!("LIBTMUX_ARENA_EVIDENCE={proof}");
    }
    Ok(())
}
