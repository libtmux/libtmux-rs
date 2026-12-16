//! A captured command environment without a runtime dependency.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(in crate::tokio) struct LaunchContext {
    pub(in crate::tokio) executable: OsString,
    pub(in crate::tokio) arg0: Option<OsString>,
    pub(in crate::tokio) current_dir: Option<PathBuf>,
    pub(in crate::tokio) environment: Vec<(OsString, Option<OsString>)>,
}

impl LaunchContext {
    pub(in crate::tokio) fn new(executable: impl Into<OsString>) -> Self {
        Self {
            executable: executable.into(),
            arg0: None,
            current_dir: None,
            environment: Vec::new(),
        }
    }

    pub(in crate::tokio) fn with_current_dir(mut self, current_dir: impl Into<PathBuf>) -> Self {
        self.current_dir = Some(current_dir.into());
        self
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn with_pinned_executable(
        mut self,
        executable: impl Into<OsString>,
        arg0: impl Into<OsString>,
    ) -> Self {
        self.executable = executable.into();
        self.arg0 = Some(arg0.into());
        self
    }

    pub(in crate::tokio) fn with_environment(
        mut self,
        key: impl Into<OsString>,
        value: impl Into<OsString>,
    ) -> Self {
        self.environment.push((key.into(), Some(value.into())));
        self
    }

    pub(in crate::tokio) fn with_environment_removed(mut self, key: impl Into<OsString>) -> Self {
        self.environment.push((key.into(), None));
        self
    }

    pub(in crate::tokio) fn command(&self, arguments: &[OsString]) -> std::process::Command {
        let mut command = std::process::Command::new(&self.executable);
        if let Some(arg0) = &self.arg0 {
            command.arg0(arg0);
        }
        command.args(arguments).process_group(0);
        if let Some(current_dir) = &self.current_dir {
            command.current_dir(current_dir);
        }
        for (key, value) in &self.environment {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command
    }

    pub(in crate::tokio) fn executable(&self) -> &OsStr {
        &self.executable
    }

    pub(in crate::tokio) fn current_dir(&self) -> Option<&Path> {
        self.current_dir.as_deref()
    }

    pub(in crate::tokio) fn resolved_executable(&self) -> Option<PathBuf> {
        let working_directory = self.current_dir()?;
        if !working_directory.is_absolute() || !working_directory.is_dir() {
            return None;
        }
        let executable = self.executable.as_os_str();
        if executable.as_bytes().is_empty() || executable.as_bytes().contains(&0) {
            return None;
        }

        if executable.as_bytes().contains(&b'/') {
            let configured = Path::new(executable);
            let candidate = if configured.is_absolute() {
                configured.to_path_buf()
            } else {
                working_directory.join(configured)
            };
            return runnable_file(&candidate).then_some(candidate);
        }

        let path = self
            .environment
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .and_then(|(_, value)| value.as_deref())?;
        if path.as_bytes().contains(&0) {
            return None;
        }
        std::env::split_paths(path).find_map(|directory| {
            let directory = if directory.is_absolute() {
                directory
            } else {
                working_directory.join(directory)
            };
            let candidate = directory.join(executable);
            runnable_file(&candidate).then_some(candidate)
        })
    }

    #[cfg(test)]
    #[expect(
        clippy::option_option,
        reason = "tests distinguish an absent action from removal and assignment"
    )]
    pub(in crate::tokio) fn environment_value(&self, key: &OsStr) -> Option<Option<&OsStr>> {
        self.environment
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value.as_deref())
    }
}

fn runnable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}
