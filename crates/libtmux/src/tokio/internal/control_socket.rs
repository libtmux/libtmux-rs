use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use super::process::LaunchContext;
use crate::control_executable::Executable;
use crate::owned_socket::ControlLink;
use crate::tokio::Error;

pub(in crate::tokio) struct PinnedSocket {
    link: Box<ControlLink>,
}

pub(in crate::tokio) struct PinnedExecutable {
    path: OsString,
    arg0: OsString,
    wrapper: Option<PathBuf>,
    _source: File,
}

impl PinnedExecutable {
    pub(in crate::tokio) fn path(&self) -> &std::ffi::OsStr {
        &self.path
    }

    pub(in crate::tokio) fn arg0(&self) -> &std::ffi::OsStr {
        &self.arg0
    }

    pub(in crate::tokio) fn wrapper(&self) -> Option<&Path> {
        self.wrapper.as_deref()
    }
}

impl PinnedSocket {
    pub(in crate::tokio) fn pin_executable(
        &mut self,
        launch: &LaunchContext,
    ) -> Result<PinnedExecutable, Error> {
        let path = launch
            .resolved_executable()
            .ok_or_else(|| Error::control_mode(io::ErrorKind::NotFound.into()))?;
        let arg0 = path.clone().into_os_string();
        let mut source = File::open(&path).map_err(Error::control_mode)?;
        let kind = Executable::inspect(&source).map_err(Error::control_mode)?;
        #[cfg(target_os = "linux")]
        if kind == Executable::Elf {
            use std::os::fd::AsRawFd as _;
            return Ok(PinnedExecutable {
                path: format!("/proc/self/fd/{}", source.as_raw_fd()).into(),
                arg0,
                wrapper: None,
                _source: source,
            });
        }
        let wrapper = (kind == Executable::Script).then_some(path);
        let copy = self
            .link
            .copy_client(&mut source)
            .map_err(Error::control_mode)?;
        Ok(PinnedExecutable {
            path: copy.into_os_string(),
            arg0,
            wrapper,
            _source: source,
        })
    }
    pub(in crate::tokio) fn new(socket: &Path) -> Result<Self, Error> {
        ControlLink::new(socket)
            .map(|link| Self {
                link: Box::new(link),
            })
            .map_err(Error::control_mode)
    }

    pub(in crate::tokio) fn arguments(&self, global: &[OsString]) -> Vec<OsString> {
        let pin = self.link.socket().into_os_string();
        // Keep launch flags, replacing the one captured endpoint selector.
        let mut selected = Vec::with_capacity(global.len() + 2);
        let mut replaced = false;
        let mut index = 0;
        while index < global.len() {
            if global[index] == "-S" || global[index] == "-L" {
                selected.push(OsString::from("-S"));
                selected.push(pin.clone());
                replaced = true;
                index += 2;
            } else {
                selected.push(global[index].clone());
                index += 1;
            }
        }
        // With no selector, tmux was left to pick, and would pick again.
        if !replaced {
            selected.splice(0..0, [OsString::from("-S"), pin]);
        }
        selected
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::net::UnixListener;

    use super::PinnedSocket;

    #[cfg(feature = "test-support")]
    #[tokio::test]
    async fn a_live_link_defers_removal_but_cannot_hide_a_cleanup_failure() {
        use crate::tokio::test::{TestServer, TestServerErrorKind};

        for keep_file in [false, true] {
            let guard = TestServer::new().await.unwrap();
            let directory = guard.socket_path().parent().unwrap().to_path_buf();
            let socket = PinnedSocket::new(guard.socket_path()).unwrap();
            let error = guard.shutdown().await.unwrap_err();
            assert_eq!(error.kind(), TestServerErrorKind::CleanupFailed);
            let owner = std::fs::read_to_string(directory.join("owner"));
            let note = directory.join("note");
            if keep_file {
                std::fs::write(&note, b"keep").unwrap();
            }
            drop(socket);
            if keep_file {
                assert_eq!(std::fs::read(&note).unwrap(), b"keep");
                std::fs::remove_file(note).unwrap();
                std::fs::remove_dir(&directory).unwrap();
            }
            assert!(!directory.try_exists().unwrap());
            assert_eq!(owner.unwrap(), std::process::id().to_string());
        }
    }

    #[tokio::test]
    async fn an_expired_control_attach_cannot_start_its_executable() {
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use crate::tokio::command::{CommandRequest, RequestId};
        use crate::tokio::internal::process::{LaunchContext, PersistentChild, PersistentClients};
        use crate::tokio::{Command, ControlClientLimits, ControlModeErrorKind, Error};
        use libtmux_core::{CreationNonce, control::ControlProbe};

        let directory = crate::fixture::directory().unwrap();
        let socket = directory.path().join("s");
        let _listener = UnixListener::bind(&socket).unwrap();
        let mut carrier = PinnedSocket::new(&socket).unwrap();
        let launch = LaunchContext::new("/bin/true").with_current_dir(directory.path());
        let executable = carrier.pin_executable(&launch).unwrap();
        let request_id = RequestId::new(1);
        let request = CommandRequest::with_global_argv(request_id, &[], Command::new("attach"));
        let clients = PersistentClients::new(ControlClientLimits::default());
        let deadline = tokio::time::Instant::now() + Duration::from_millis(10);
        let reservation = clients
            .reserve(request_id, request.summary().clone(), Some(deadline))
            .await
            .unwrap();
        let probe = ControlProbe::new("$0".parse().unwrap(), CreationNonce::from_bytes([0x10; 16]));
        let identity = probe.decode_control_report(
            b"unknown command: libtmux-control-challenge:10101010101010101010101010101010:3.8,123,456,$0\n"
        ).unwrap();

        tokio::time::sleep_until(deadline).await;
        let client_pids = Arc::new(Mutex::default());
        let result = PersistentChild::spawn(
            launch,
            request,
            reservation.with_pins(carrier, executable),
            Arc::clone(&client_pids),
            identity,
        )
        .await;
        let refused = matches!(
            &result,
            Err(Error::ControlMode {
                kind: ControlModeErrorKind::DispatchTimedOut,
                ..
            })
        );
        let registered = client_pids.lock().unwrap().clone();
        drop(result);
        clients.shutdown().await;
        assert!(
            registered.is_empty(),
            "expired attach launched OS client {registered:?}"
        );
        assert!(
            refused,
            "an expired reservation must refuse OS child startup"
        );
    }

    fn arguments(global: &[&str]) -> (Vec<OsString>, OsString) {
        let directory = crate::fixture::directory().expect("temporary directory");
        let socket = directory.path().join("server.sock");
        let _listener = UnixListener::bind(&socket).expect("socket inode");
        let pinned = PinnedSocket::new(&socket).expect("socket pins");
        let pin = pinned.link.socket().into_os_string();
        let global: Vec<OsString> = global.iter().map(OsString::from).collect();
        (pinned.arguments(&global), pin)
    }

    #[test]
    fn a_path_selector_is_replaced_in_place() {
        let (selected, pin) = arguments(&["-S", "/elsewhere.sock", "-f", "tmux.conf", "-u"]);

        assert_eq!(
            selected,
            [
                OsString::from("-S"),
                pin,
                OsString::from("-f"),
                OsString::from("tmux.conf"),
                OsString::from("-u")
            ]
        );
    }

    #[test]
    fn a_name_selector_becomes_the_pinned_path() {
        let (selected, pin) = arguments(&["-L", "named", "-2", "-u"]);

        assert_eq!(
            selected,
            [
                OsString::from("-S"),
                pin,
                OsString::from("-2"),
                OsString::from("-u")
            ]
        );
    }

    #[test]
    fn no_selector_gets_the_pinned_path_in_front() {
        let (selected, pin) = arguments(&["-u"]);

        assert_eq!(selected, [OsString::from("-S"), pin, OsString::from("-u")]);
    }

    #[test]
    fn launch_flags_alone_still_get_the_pinned_path() {
        let (selected, pin) = arguments(&["-N", "-f", "tmux.conf", "-2", "-u"]);

        assert_eq!(selected.len(), 7);
        assert_eq!(selected[..2], [OsString::from("-S"), pin]);
        assert_eq!(
            selected[2..],
            ["-N", "-f", "tmux.conf", "-2", "-u"].map(OsString::from)
        );
    }
}
