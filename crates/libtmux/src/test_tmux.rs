use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn is_runnable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn mise_target(path: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(path).ok()?;
    (resolved.file_name() == Some(OsStr::new("mise"))).then_some(resolved)
}

/// Resolve a `tmux` executable past multi-call `mise` shims before an isolated
/// test process clears `HOME` and `MISE_*` variables.
pub(crate) fn resolve_tmux_past_shims(configured: &OsStr) -> OsString {
    if configured.is_empty() {
        return configured.to_owned();
    }

    let path = Path::new(configured);
    let path_env = std::env::var_os("PATH");
    let candidate = if path.components().count() > 1 || path.is_absolute() {
        if !is_runnable(path) {
            return configured.to_owned();
        }
        path.to_path_buf()
    } else {
        let Some(ref path_env) = path_env else {
            return configured.to_owned();
        };
        let Some(found) = std::env::split_paths(path_env)
            .map(|directory| directory.join(configured))
            .find(|entry| is_runnable(entry))
        else {
            return configured.to_owned();
        };
        found
    };

    let Some(mise) = mise_target(&candidate) else {
        return configured.to_owned();
    };

    let tool = path.file_name().unwrap_or_else(|| OsStr::new("tmux"));
    if let Ok(output) = Command::new(mise)
        .arg("which")
        .arg(tool)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if output.status.success() {
            if let Ok(text) = std::str::from_utf8(&output.stdout) {
                let resolved = PathBuf::from(text.trim());
                if is_runnable(&resolved) && mise_target(&resolved).is_none() {
                    return resolved.into_os_string();
                }
            }
        }
    }

    if let Some(ref path_env) = path_env {
        if let Some(fallback) = std::env::split_paths(path_env)
            .map(|directory| directory.join(tool))
            .find(|entry| is_runnable(entry) && mise_target(entry).is_none())
        {
            return fallback.into_os_string();
        }
    }

    configured.to_owned()
}
