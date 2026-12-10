#[cfg(feature = "control-mode")]
use std::ffi::OsString;
use std::fmt;
#[cfg(feature = "control-mode")]
use std::path::PathBuf;

use super::configuration::CoreConfiguration;
#[cfg(feature = "control-mode")]
use crate::blocking::ServerIdentity;

impl CoreConfiguration {
    pub(in crate::blocking) fn command(&self) -> std::process::Command {
        self.launch.command(self.global_argv())
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) fn pin(&mut self, socket: PathBuf) {
        self.identity = ServerIdentity::from_socket_path(socket.clone());
        self.socket_name = None;
        let mut old = std::mem::take(&mut self.global_argv).into_iter();
        self.global_argv = vec![OsString::from("-S"), socket.into_os_string()];
        while let Some(argument) = old.next() {
            if argument == "-S" || argument == "-L" {
                old.next();
            } else {
                self.global_argv.push(argument);
            }
        }
        self.launch = self
            .launch
            .clone()
            .with_environment_removed("TMUX")
            .with_environment_removed("TMUX_PANE");
    }
}

impl fmt::Debug for CoreConfiguration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CoreConfiguration")
            .field("identity", &self.identity)
            .field("executable", &"<redacted>")
            .field(
                "config_file",
                &self.config_file.as_ref().map(|_| "<redacted>"),
            )
            .field("timeout", &self.timeout)
            .field("output_limits", &self.output_limits())
            .field("dispatch_limits", &self.dispatch_limits())
            .finish_non_exhaustive()
    }
}
