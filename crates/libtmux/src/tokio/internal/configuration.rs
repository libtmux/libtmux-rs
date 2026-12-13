//! Captured endpoint and process configuration shared by native clients.

use std::env;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::tokio::internal::launch::LaunchContext;
#[cfg(feature = "control-mode")]
use crate::tokio::limits::ControlClientLimits;
use crate::tokio::limits::{DispatchLimits, OutputLimits};
use crate::tokio::target::endpoint_resolution::{
    EndpointInputs, IdentityError, ResolvedSocketSelector, resolve_server_endpoint,
};
use crate::tokio::{ServerConfigurationErrorKind, ServerIdentity};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// The socket path a caller names to every process it starts, as `-S`.
const SOCKET_PATH_ENV: &str = "LIBTMUX_SOCKET_PATH";

/// The socket name a caller names to every process it starts, as `-L`.
const SOCKET_NAME_ENV: &str = "LIBTMUX_SOCKET";

pub(in crate::tokio) enum SocketSelection {
    Automatic,
    Name(OsString),
    Path(PathBuf),
}

pub(in crate::tokio) struct BuildContext {
    pub(in crate::tokio) working_directory: Option<PathBuf>,
    pub(in crate::tokio) path: Option<OsString>,
    pub(in crate::tokio) inherited_tmux: Option<OsString>,
    pub(in crate::tokio) inherited_tmux_pane: Option<OsString>,
    pub(in crate::tokio) socket_root: Option<OsString>,
    pub(in crate::tokio) fallback_socket_root: Option<PathBuf>,
    pub(in crate::tokio) real_uid: u32,
    pub(in crate::tokio) socket_path_env: Option<OsString>,
    pub(in crate::tokio) socket_name_env: Option<OsString>,
}

impl BuildContext {
    pub(in crate::tokio) fn new(
        working_directory: Option<PathBuf>,
        path: Option<OsString>,
        inherited_tmux: Option<OsString>,
        inherited_tmux_pane: Option<OsString>,
        socket_root: Option<OsString>,
        fallback_socket_root: Option<PathBuf>,
        real_uid: u32,
    ) -> Self {
        Self {
            working_directory,
            path,
            inherited_tmux,
            inherited_tmux_pane,
            socket_root,
            fallback_socket_root,
            real_uid,
            socket_path_env: None,
            socket_name_env: None,
        }
    }

    /// Record what [`SOCKET_PATH_ENV`] and [`SOCKET_NAME_ENV`] held.
    pub(in crate::tokio) fn with_socket_environment(
        mut self,
        socket_path: Option<OsString>,
        socket_name: Option<OsString>,
    ) -> Self {
        self.socket_path_env = socket_path;
        self.socket_name_env = socket_name;
        self
    }

    pub(in crate::tokio) fn capture() -> Self {
        Self::new(
            env::current_dir().ok(),
            env::var_os("PATH"),
            env::var_os("TMUX"),
            env::var_os("TMUX_PANE"),
            env::var_os("TMUX_TMPDIR"),
            Path::new("/tmp").canonicalize().ok(),
            rustix::process::getuid().as_raw(),
        )
        .with_socket_environment(env::var_os(SOCKET_PATH_ENV), env::var_os(SOCKET_NAME_ENV))
    }
}

/// The socket the environment names, when the caller named none.
///
/// The path wins over the name, as tmux's `-S` does over `-L`. A value that
/// is empty or only whitespace counts as unset, each one alone.
fn environment_socket<'a>(
    path: Option<&'a OsStr>,
    name: Option<&'a OsStr>,
) -> (Option<&'a OsStr>, Option<&'a OsStr>) {
    let used = |value: Option<&'a OsStr>| {
        value.filter(|value| !value.as_bytes().iter().all(u8::is_ascii_whitespace))
    };
    match (used(path), used(name)) {
        (Some(path), _) => (Some(path), None),
        (None, name) => (None, name),
    }
}

/// The environment tmux runs in. `PATH` and `TMUX_TMPDIR` are the captured
/// ones, and `TMUX` and `TMUX_PANE` are set only when they name the server.
fn launch_context(
    executable: OsString,
    working_directory: &Path,
    path: Option<OsString>,
    tmux: Option<OsString>,
    tmux_pane: Option<OsString>,
    socket_root: Option<PathBuf>,
) -> LaunchContext {
    let set = |launch: LaunchContext, name: &str, value: Option<OsString>| match value {
        Some(value) => launch.with_environment(name, value),
        None => launch.with_environment_removed(name),
    };
    let launch = LaunchContext::new(executable).with_current_dir(working_directory);
    let launch = set(launch, "PATH", path);
    let launch = set(launch, "TMUX", tmux);
    let launch = set(launch, "TMUX_PANE", tmux_pane);
    set(
        launch,
        "TMUX_TMPDIR",
        socket_root.map(PathBuf::into_os_string),
    )
}

#[derive(Clone)]
pub(in crate::tokio) struct CoreConfiguration {
    pub(in crate::tokio) identity: ServerIdentity,
    pub(in crate::tokio) socket_name: Option<OsString>,
    pub(in crate::tokio) config_file: Option<PathBuf>,
    pub(in crate::tokio) colors: Option<u16>,
    pub(in crate::tokio) timeout: Duration,
    pub(in crate::tokio) global_argv: Vec<OsString>,
    pub(in crate::tokio) launch: LaunchContext,
    pub(in crate::tokio) output_limits: OutputLimits,
    pub(in crate::tokio) dispatch_limits: DispatchLimits,
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) control_client_limits: ControlClientLimits,
    #[cfg(feature = "test-support")]
    pub(in crate::tokio) synchronous_reap_on_supervisor_drop: bool,
}

impl CoreConfiguration {
    pub(in crate::tokio) const fn output_limits(&self) -> OutputLimits {
        self.output_limits
    }

    pub(in crate::tokio) const fn dispatch_limits(&self) -> DispatchLimits {
        self.dispatch_limits
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) const fn control_client_limits(&self) -> ControlClientLimits {
        self.control_client_limits
    }

    /// Replace the budgets this server's dispatches run under.
    pub(in crate::tokio) const fn with_limits(
        mut self,
        output: OutputLimits,
        dispatch: DispatchLimits,
    ) -> Self {
        self.output_limits = output;
        self.dispatch_limits = dispatch;
        self
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) const fn with_control_client_limits(
        mut self,
        limits: ControlClientLimits,
    ) -> Self {
        self.control_client_limits = limits;
        self
    }

    pub(in crate::tokio) fn resolve(
        selection: &SocketSelection,
        config_file: Option<PathBuf>,
        colors: Option<u16>,
        executable: OsString,
        timeout: Duration,
        context: BuildContext,
    ) -> Result<Self, ServerConfigurationErrorKind> {
        let working_directory = context
            .working_directory
            .filter(|path| path.is_absolute())
            .ok_or(ServerConfigurationErrorKind::WorkingDirectoryUnavailable)?;

        if !matches!(colors, None | Some(256)) {
            return Err(ServerConfigurationErrorKind::InvalidColorMode);
        }

        let (explicit_path, socket_name) = match selection {
            SocketSelection::Automatic => environment_socket(
                context.socket_path_env.as_deref(),
                context.socket_name_env.as_deref(),
            ),
            SocketSelection::Name(name) => (None, Some(name.as_os_str())),
            SocketSelection::Path(path) => (Some(path.as_os_str()), None),
        };
        let inputs = EndpointInputs::new(
            &working_directory,
            context.socket_root.as_deref(),
            context.real_uid,
            context.inherited_tmux.as_deref(),
        )
        .with_captured_fallback_socket_root(context.fallback_socket_root.as_deref());
        let endpoint = resolve_server_endpoint(explicit_path, socket_name, inputs)
            .map_err(|error| map_identity_error(&error))?;
        let identity = endpoint.identity;
        // tmux copies the resolved pathname, including its NUL, into sun_path.
        // Empty paths and embedded NULs were rejected during resolution.
        let socket = identity.socket_path();
        if SocketAddr::from_pathname(socket).is_err() {
            return Err(ServerConfigurationErrorKind::SocketPathTooLong {
                bytes: socket.as_os_str().len(),
            });
        }
        // With nothing chosen, tmux gets neither `-S` nor `-L` and picks the
        // server itself: the one `TMUX` names, else its default socket.
        let (socket_name, mut global_argv, inherited, left_to_tmux, socket_root) =
            match endpoint.selector {
                ResolvedSocketSelector::Path {
                    path,
                    inherited,
                    left_to_tmux,
                } => (
                    None,
                    if left_to_tmux {
                        Vec::new()
                    } else {
                        vec![OsString::from("-S"), path.into_os_string()]
                    },
                    inherited,
                    left_to_tmux,
                    None,
                ),
                ResolvedSocketSelector::Name {
                    name,
                    socket_root,
                    configured,
                } => (
                    configured.then(|| name.clone()),
                    if configured {
                        vec![OsString::from("-L"), name]
                    } else {
                        Vec::new()
                    },
                    false,
                    false,
                    Some(socket_root),
                ),
            };

        let config_file = config_file
            .map(|path| capture_config_path(&path, &working_directory))
            .transpose()?;
        if let Some(path) = &config_file {
            global_argv.push(OsString::from("-f"));
            global_argv.push(path.as_os_str().to_os_string());
        }
        if colors == Some(256) {
            global_argv.push(OsString::from("-2"));
        }
        // tmux replaces every byte outside `0x20..=0x7e` with `_` when it does
        // not believe its client speaks UTF-8, and it decides that from the
        // client process's own `TMUX`, `LANG`, `LC_ALL`, and `LC_CTYPE`. This
        // crate unsets `TMUX` unless it names the server, and inherits whatever
        // locale its caller had, so a listing run from a container or a unit
        // file returned `______` for a name and no error. `-u` says it
        // directly instead of hoping.
        global_argv.push(OsString::from("-u"));

        let launch = launch_context(
            executable,
            &working_directory,
            context.path,
            left_to_tmux.then_some(context.inherited_tmux).flatten(),
            inherited.then_some(context.inherited_tmux_pane).flatten(),
            socket_root,
        );

        Ok(Self {
            identity,
            socket_name,
            config_file,
            colors,
            timeout,
            global_argv,
            launch,
            output_limits: OutputLimits::default(),
            dispatch_limits: DispatchLimits::default(),
            #[cfg(feature = "control-mode")]
            control_client_limits: ControlClientLimits::default(),
            #[cfg(feature = "test-support")]
            synchronous_reap_on_supervisor_drop: false,
        })
    }

    pub(in crate::tokio) fn default_timeout() -> Duration {
        DEFAULT_TIMEOUT
    }

    pub(in crate::tokio) fn live_only(mut self) -> Self {
        if self.global_argv.first().is_none_or(|arg| arg != "-N") {
            self.global_argv.insert(0, OsString::from("-N"));
        }
        self
    }

    pub(in crate::tokio) fn prevent_server_start(self) -> Self {
        let mut config = self.live_only();
        config.launch = config.launch.with_environment("TERM", "xterm-256color");
        for name in [
            "TMUX",
            "TMUX_PANE",
            "LIBTMUX_SOCKET",
            "LIBTMUX_SOCKET_PATH",
            "LIBTMUX_SOCKET_NAME",
        ] {
            config.launch = config.launch.with_environment_removed(name);
        }
        #[cfg(feature = "test-support")]
        {
            config.synchronous_reap_on_supervisor_drop = true;
        }
        config
    }

    pub(in crate::tokio) fn identity(&self) -> &ServerIdentity {
        &self.identity
    }

    pub(in crate::tokio) fn socket_name(&self) -> Option<&OsStr> {
        self.socket_name.as_deref()
    }

    pub(in crate::tokio) fn config_file(&self) -> Option<&Path> {
        self.config_file.as_deref()
    }

    pub(in crate::tokio) const fn colors(&self) -> Option<u16> {
        self.colors
    }

    pub(in crate::tokio) fn executable(&self) -> &OsStr {
        self.launch.executable()
    }

    pub(in crate::tokio) fn resolved_executable(&self) -> Option<PathBuf> {
        self.launch.resolved_executable()
    }

    pub(in crate::tokio) const fn timeout(&self) -> Duration {
        self.timeout
    }

    #[cfg(test)]
    pub(in crate::tokio) fn working_directory(&self) -> &Path {
        self.launch
            .current_dir()
            .expect("resolved Core launch context has a working directory")
    }

    pub(in crate::tokio) fn global_argv(&self) -> &[OsString] {
        &self.global_argv
    }

    #[cfg(test)]
    #[allow(
        clippy::option_option,
        reason = "tests distinguish an absent action from removal and assignment"
    )]
    pub(in crate::tokio) fn environment_value(&self, key: &OsStr) -> Option<Option<&OsStr>> {
        self.launch.environment_value(key)
    }
}

fn capture_config_path(
    path: &Path,
    working_directory: &Path,
) -> Result<PathBuf, ServerConfigurationErrorKind> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(ServerConfigurationErrorKind::InvalidConfigPath);
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(working_directory.join(path))
    }
}

fn map_identity_error(error: &IdentityError) -> ServerConfigurationErrorKind {
    match error {
        IdentityError::EmptySocketPath | IdentityError::SocketPathContainsNul => {
            ServerConfigurationErrorKind::InvalidSocketPath
        }
        IdentityError::RelativeWorkingDirectory => {
            ServerConfigurationErrorKind::WorkingDirectoryUnavailable
        }
        IdentityError::ConflictingSelectors => {
            ServerConfigurationErrorKind::ConflictingSocketSelectors
        }
        IdentityError::InvalidSocketName => ServerConfigurationErrorKind::InvalidSocketName,
        IdentityError::NoSocketRoot => ServerConfigurationErrorKind::SocketRootUnavailable,
    }
}
