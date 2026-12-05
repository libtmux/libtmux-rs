use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{CliError, Result, document};

const EXTENSIONS: [&str; 3] = ["yaml", "yml", "json"];

pub(super) fn workspace_extension(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?;
    EXTENSIONS
        .into_iter()
        .find(|supported| extension.eq_ignore_ascii_case(supported))
}

pub(super) fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

/// The variables `text` names as `$NAME` or `${NAME...}`, for a shell to
/// expand. A braced form counts by its leading name, as in `${NAME:-default}`.
pub(super) fn referenced(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('$').filter_map(|(index, _)| {
        let tail = &text[index + 1..];
        let tail = tail.strip_prefix('{').unwrap_or(tail);
        let end = tail
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(tail.len());
        let name = &tail[..end];
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            .then_some(name)
    })
}

fn expand_user(path: &str) -> PathBuf {
    if path == "~" {
        home()
    } else if let Some(tail) = path.strip_prefix("~/") {
        home().join(tail)
    } else {
        PathBuf::from(path)
    }
}

pub(super) fn expand(text: &str) -> String {
    let mut text = expand_user(text).to_string_lossy().into_owned();
    let mut output = String::new();
    while let Some(index) = text.find('$') {
        output.push_str(&text[..index]);
        let tail = &text[index + 1..];
        let (name, consumed) = if let Some(tail) = tail.strip_prefix('{') {
            if let Some(end) = tail.find('}') {
                (&tail[..end], end + 2)
            } else {
                ("", 0)
            }
        } else {
            let end = tail
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(tail.len());
            (&tail[..end], end)
        };
        if name.is_empty() {
            output.push('$');
            text = tail.to_owned();
            continue;
        }
        if let Ok(value) = std::env::var(name) {
            output.push_str(&value);
        } else {
            output.push_str(&text[index..index + 1 + consumed]);
        }
        text = tail[consumed..].to_owned();
    }
    output.push_str(&text);
    output
}

pub(super) fn masked(path: &Path) -> String {
    path.strip_prefix(home()).map_or_else(
        |_| path.to_string_lossy().into_owned(),
        |tail| {
            if tail.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", tail.display())
            }
        },
    )
}

/// Where a new workspace belongs: the first directory `load <name>` searches
/// that exists, else `$TMUXP_CONFIGDIR` when set, else
/// `$XDG_CONFIG_HOME/tmuxp`. Saving there creates it.
pub(super) fn workspace_dir() -> PathBuf {
    let dirs = global_dirs();
    dirs.iter()
        .find(|path| path.is_dir())
        .or_else(|| dirs.first())
        .cloned()
        .unwrap_or_else(|| home().join(".tmuxp"))
}

pub(super) fn global_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(path) = std::env::var_os("TMUXP_CONFIGDIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(expand(&path.to_string_lossy())));
    }
    dirs.push(
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| home().join(".config"), PathBuf::from)
            .join("tmuxp"),
    );
    dirs.push(home().join(".tmuxp"));
    let mut seen = BTreeSet::new();
    dirs.retain(|path| seen.insert(path.clone()));
    dirs
}

pub(super) fn global_metadata() -> Result<Vec<Value>> {
    let mut active = false;
    global_dirs().into_iter().map(|path| {
        let exists = path.is_dir();
        let selected = exists && !active;
        active |= exists;
        let count = workspace_files(&path)?.len();
        let source = if std::env::var_os("TMUXP_CONFIGDIR").is_some_and(|raw| Path::new(&expand(&raw.to_string_lossy())) == path) { "$TMUXP_CONFIGDIR" }
        else if path == home().join(".tmuxp") { "Legacy" }
        else if std::env::var_os("XDG_CONFIG_HOME").is_some() { "$XDG_CONFIG_HOME/tmuxp" } else { "XDG default" };
        Ok(json!({"path":masked(&path),"source":source,"exists":exists,"workspace_count":count,"active":selected}))
    }).collect()
}

fn project(directory: &Path) -> Option<PathBuf> {
    EXTENSIONS
        .into_iter()
        .map(|ext| directory.join(format!(".tmuxp.{ext}")))
        .find(|p| p.is_file())
}

fn workspace_files(directory: &Path) -> Result<Vec<PathBuf>> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths = std::fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.retain(|path| workspace_extension(path).is_some() && path.is_file());
    paths.sort();
    Ok(paths)
}

fn exact_path(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        project(path)
    } else {
        path.is_file().then(|| path.to_owned())
    }
}

fn candidate(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return project(path);
    }
    std::iter::once(path.to_owned())
        .chain(EXTENSIONS.into_iter().map(|ext| path.with_extension(ext)))
        .find(|p| p.is_file())
}

fn resolve_name(name: &Path, directory: &Path) -> Result<Option<PathBuf>> {
    let path = directory.join(name);
    // A filename given with its suffix can also be the stem of another file.
    if name.extension().is_some() {
        if let Some(found) = exact_path(name).or_else(|| exact_path(&path)) {
            return Ok(Some(found));
        }
    }
    let mut matches: Vec<_> = workspace_files(directory)?
        .into_iter()
        .filter(|file| file.file_stem() == Some(name.as_os_str()))
        .collect();
    match matches.len() {
        0 if workspace_extension(name).is_some() => {
            Ok(candidate(name).or_else(|| candidate(&path)))
        }
        0 => Ok(exact_path(&path)),
        1 => Ok(matches.pop()),
        _ => {
            let choices = matches
                .iter()
                .map(|path| format!("{:?}", masked(path)))
                .collect::<Vec<_>>()
                .join(", ");
            Err(CliError::usage(format!(
                "workspace name {:?} matches {choices}. Choose a file by its path.",
                name.as_os_str(),
            )))
        }
    }
}

fn resolve_directory(importer: Option<&str>) -> PathBuf {
    match importer {
        Some("teamocil") => home().join(".teamocil"),
        Some("tmuxinator") => std::env::var("TMUXINATOR_CONFIG").map_or_else(
            |_| home().join(".tmuxinator"),
            |value| PathBuf::from(expand(&value)),
        ),
        _ => workspace_dir(),
    }
}

fn resolve_path(path: &Path, directory: &Path) -> Result<Option<PathBuf>> {
    if path.file_name() == Some(path.as_os_str()) {
        resolve_name(path, directory)
    } else {
        Ok(candidate(path))
    }
}

pub(super) fn resolve(name: &str, importer: Option<&str>) -> Result<PathBuf> {
    let directory = resolve_directory(importer);
    let literal = expand_user(name);
    if let Some(found) = resolve_path(&literal, &directory)? {
        return Ok(found.canonicalize()?);
    }

    let expanded = PathBuf::from(expand(name));
    if expanded != literal {
        if let Some(found) = resolve_path(&expanded, &directory)? {
            return Ok(found.canonicalize()?);
        }
    }

    if expanded.file_name() == Some(expanded.as_os_str())
        && expanded.extension().is_none()
        && candidate(&expanded).is_some()
    {
        return Err(CliError::new(
            "workspace_not_found",
            format!(
                "{name:?} is not in {}; to use the one in this directory, write ./{name}",
                masked(&directory)
            ),
        ));
    }
    Err(CliError::new(
        "workspace_not_found",
        format!("workspace source {name:?} was not found"),
    ))
}

pub(super) fn paths() -> Result<Vec<(PathBuf, &'static str)>> {
    let mut paths = Vec::new();
    let cwd = std::env::current_dir()?;
    for directory in cwd.ancestors() {
        if let Some(path) = project(directory) {
            paths.push((path, "local"));
        }
        if directory == home() {
            break;
        }
    }
    paths.extend(
        workspace_files(&workspace_dir())?
            .into_iter()
            .map(|path| (path, "global")),
    );
    let mut seen = BTreeSet::new();
    paths.retain(|(path, _)| seen.insert(path.clone()));
    Ok(paths)
}

pub(super) fn records(full: bool) -> Result<Vec<Value>> {
    paths()?.into_iter().map(|(path, source)| {
        let metadata = path.metadata()?;
        let parsed = document::read(&path);
        let mut record = json!({
            "name":path.file_stem().unwrap_or_default().to_string_lossy(),
            "path":masked(&path), "format": if workspace_extension(&path) == Some("json") {"json"} else {"yaml"},
            "size":metadata.len(), "mtime":metadata.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs().to_string()),
            "session_name":parsed.as_ref().ok().and_then(|v| v.get("session_name")).cloned().unwrap_or(Value::Null), "source":source,
        });
        match parsed {
            Ok(value) if full => { record["config"] = value; }
            Err(error) => { record["error"] = json!(error.message); }
            _ => {}
        }
        Ok(record)
    }).collect()
}
