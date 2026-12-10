use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use super::configuration::{BuildContext, CoreConfiguration, SocketSelection};
#[cfg(feature = "control-mode")]
use crate::blocking::ServerIdentity;

impl CoreConfiguration {
    pub(in crate::blocking) fn explicit(socket: PathBuf) -> std::io::Result<Self> {
        Self::resolve(
            &SocketSelection::Path(socket),
            None,
            None,
            OsString::from("tmux"),
            Duration::from_secs(5),
            BuildContext::capture(),
        )
        .map(|configuration| {
            configuration.with_limits(
                crate::blocking::OutputLimits::default(),
                crate::blocking::DispatchLimits::default().acquire_timeout(Some(Duration::ZERO)),
            )
        })
        .map_err(|error| {
            std::io::Error::other(crate::blocking::ObjectError::invalid_server_configuration(
                error,
            ))
        })
    }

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
