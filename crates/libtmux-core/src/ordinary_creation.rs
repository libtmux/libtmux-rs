use crate::{Command, CommandChain, Error, NewSession, Operand, SessionName};
use std::ffi::{OsStr, OsString};
use std::fmt;

/// A fresh per-dispatch marker for an ordinary creation receipt.
///
/// The driver supplies 128 bits from an OS random source for each submission.
/// Reusing a nonce allows old or independently printed rows to imitate this
/// request. The marker distinguishes output provenance; it does not authenticate
/// a tmux daemon, client executable or configuration that can inspect it.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, NewSession};
///
/// # let fresh_os_random_bytes = [0x5a; 16];
/// let nonce = CreationNonce::from_bytes(fresh_os_random_bytes);
/// let operands = NewSession::new("work").ordinary_operands(nonce);
/// assert_eq!(operands[0].as_os_str(), "-d");
/// ```
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CreationNonce([u8; 16]);

impl CreationNonce {
    /// Bind driver-supplied fresh OS entropy to one creation dispatch.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub(crate) fn encoded(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut encoded = String::with_capacity(32);
        for byte in self.0 {
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
        encoded
    }

    /// The nonce-bound identity projection for a native creation command.
    #[doc(hidden)]
    #[must_use]
    pub fn projection(self) -> String {
        format!(
            "libtmux-create:{} {} :end",
            self.encoded(),
            NewSession::RECEIPT_FORMAT
        )
    }

    pub(crate) fn receipt_row(self, stdout: &[u8]) -> Option<Vec<u8>> {
        let mut row = self.marked_row(stdout, "libtmux-create")?.to_vec();
        row.push(b'\n');
        Some(row)
    }

    pub(crate) fn marked_row<'a>(self, stdout: &'a [u8], marker: &str) -> Option<&'a [u8]> {
        let encoded = self.encoded();
        let prefix = format!("{marker}:{encoded} ");
        let payload = stdout.strip_prefix(prefix.as_bytes())?;
        let mut occurrences = stdout
            .windows(encoded.len())
            .filter(|candidate| *candidate == encoded.as_bytes());
        if occurrences.next().is_none() || occurrences.next().is_some() {
            return None;
        }
        let end = payload.iter().position(|byte| *byte == b'\n')?;
        payload[..end].strip_suffix(b" :end")
    }
}

impl fmt::Debug for CreationNonce {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CreationNonce(<redacted>)")
    }
}

fn exact_session_format(name: &SessionName) -> Result<String, Error> {
    let literal = name.as_str();
    // Older tmux escapes dollar variables and control bytes. Every supported
    // release doubles backslashes in stored names.
    if literal.contains('\\')
        || literal.chars().any(char::is_control)
        || literal.as_bytes().windows(2).any(|pair| {
            pair[0] == b'$' && (pair[1].is_ascii_alphabetic() || matches!(pair[1], b'_' | b'{'))
        })
    {
        return Err(Error::InvalidSessionName);
    }
    // The comparison sits inside a session loop. Expand punctuation only
    // after tmux has split the comparison and the loop into arguments.
    let mut encoded = String::with_capacity(literal.len());
    for character in literal.chars() {
        match character {
            '#' => encoded.push_str("#{a:35}"),
            '%' => encoded.push_str("#{a:37}"),
            ',' => encoded.push_str("#{a:44}"),
            '}' => encoded.push_str("#{a:125}"),
            _ => encoded.push(character),
        }
    }
    Ok(encoded)
}

impl NewSession {
    /// Encode one detached request with distinct creation and exact lookup replies.
    ///
    /// # Errors
    ///
    /// Rejects a format name, a name tmux may rewrite or an operand containing NUL.
    #[doc(hidden)]
    pub fn find_or_create_arguments(&self, nonce: CreationNonce) -> Result<Vec<OsString>, Error> {
        let name = self
            .name
            .literal_value()
            .and_then(OsStr::to_str)
            .ok_or(Error::InvalidSessionName)?;
        let name = SessionName::new(name).map_err(|_| Error::InvalidSessionName)?;
        let literal = exact_session_format(&name)?;
        let exact = format!("#{{==:#{{session_name}},{literal}}}");
        let reuse = Command::new("list-sessions")
            .arg("-f")
            .arg(&exact)
            .arg("-F")
            .sensitive_arg(format!(
                "libtmux-reuse:{} #{{pid}},#{{start_time}} #{{session_id}} :end",
                nonce.encoded()
            ));
        let create = Command::new_session(self, &nonce.projection());
        let choose = Command::new("if-shell")
            .arg("-F")
            .sensitive_arg(format!("#{{S:#{{?{exact},1,}}}}"))
            .sensitive_arg(reuse.nested_line().ok_or(Error::InvalidSessionOperand)?)
            .sensitive_arg(create.nested_line().ok_or(Error::InvalidSessionOperand)?);
        // A nested new-session alone cannot start a cold endpoint.
        Ok(CommandChain::new(Command::new("start-server"))
            .then(choose)
            .into_argv(&[])
            .0)
    }

    /// Encode ordinary creation operands with a request-specific print marker.
    ///
    /// A native driver must generate a fresh [`CreationNonce`] for every
    /// dispatch and use that same nonce when decoding. No control client is
    /// attached. The ordinary decoder accepts only the first complete record;
    /// the same nonce appearing again makes the reply ambiguous.
    #[must_use]
    pub fn ordinary_operands(&self, nonce: CreationNonce) -> Vec<Operand> {
        self.operands(&nonce.projection())
    }

    /// Encode ordinary process argv for a request-specific creation receipt.
    ///
    /// This has no `-C` flag. Global endpoint and configuration arguments belong
    /// before the returned vector. Literal trailing semicolons remain values.
    #[cfg(any(unix, windows))]
    #[must_use]
    pub fn ordinary_arguments(&self, nonce: CreationNonce) -> Vec<OsString> {
        let mut arguments = vec![OsString::from("new-session")];
        arguments.extend(
            self.ordinary_operands(nonce)
                .iter()
                .map(|operand| crate::operand::argv_operand(operand.as_os_str())),
        );
        arguments
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::{CreatedSession, Effect, Error, Reply, supervision};

    const NONCE: CreationNonce = CreationNonce::from_bytes([0xab; 16]);
    const RECEIPT: &[u8] =
        b"libtmux-create:abababababababababababababababab 123 456 %1 $2 @3 :end\n";
    const REUSE: &[u8] = b"libtmux-reuse:abababababababababababababababab 123,456 $2 :end\n";

    #[test]
    fn find_or_create_requires_a_unique_complete_branch_marker() {
        let socket = Path::new("/socket");
        let decode = |status, stdout: &[u8], late| {
            Reply::new(status, stdout.to_vec(), 0, late).find_or_create_session(
                NewSession::new("work"),
                socket,
                NONCE,
                b"",
            )
        };
        let receipt = creation(Some(0), RECEIPT, false).unwrap();
        assert_eq!(
            decode(Some(0), REUSE, false).unwrap(),
            crate::SessionOutcome::Reused(receipt.session_key())
        );
        for stdout in [
            Vec::new(),
            REUSE[..REUSE.len() - 1].to_vec(),
            [REUSE, REUSE].concat(),
            [REUSE, RECEIPT].concat(),
            [RECEIPT, REUSE].concat(),
            [b"hook output\n".as_slice(), REUSE].concat(),
            b"libtmux-reuse:abababababababababababababababab 0,456 $2 :end\n".to_vec(),
            b"libtmux-reuse:abababababababababababababababab 123,456 %2 :end\n".to_vec(),
            b"libtmux-reuse:abababababababababababababababab 123,456 $2 extra :end\n".to_vec(),
            b"libtmux-reuse:abababababababababababababababac 123,456 $2 :end\n".to_vec(),
        ] {
            let error = decode(Some(0), &stdout, false).unwrap_err();
            assert_eq!(error.effect(), Effect::Unknown);
            assert!(error.creation_evidence().is_none());
        }
        for (status, late) in [(Some(0), true), (Some(1), false), (None, false)] {
            let error = decode(status, REUSE, late).unwrap_err();
            assert_eq!(error.effect(), Effect::Observation);
            assert!(error.creation_evidence().is_none());
            let error = decode(status, RECEIPT, late).unwrap_err();
            assert_eq!(error.creation_receipt(), Some(&receipt));
        }
        let interrupted =
            Reply::interrupted_ordinary_creation(socket, NONCE, REUSE, Error::Deadline);
        assert!(interrupted.creation_evidence().is_none());
    }

    fn creation(status: Option<i32>, bytes: &[u8], late: bool) -> Result<CreatedSession, Error> {
        Reply::new(status, bytes.to_vec(), 0, late).ordinary_creation(
            NewSession::new("work"),
            Path::new("/socket"),
            NONCE,
        )
    }

    #[test]
    fn window_and_split_receipts_retain_their_creation_kind() {
        use crate::{CreationKind, CreationReceipt, NewWindow, SplitDirection, SplitPane};

        let window = Reply::new(Some(0), RECEIPT.to_vec(), 0, false)
            .ordinary_creation_as(CreationKind::Window, Path::new("/socket"), NONCE, b"")
            .unwrap();
        assert!(matches!(window, CreationReceipt::Window(_)));
        let pane = Reply::new(Some(0), RECEIPT.to_vec(), 0, false)
            .ordinary_creation_as(CreationKind::Pane, Path::new("/socket"), NONCE, b"")
            .unwrap();
        assert!(matches!(pane, CreationReceipt::Pane(_)));
        let failure = Reply::new(Some(1), RECEIPT.to_vec(), 3, false)
            .ordinary_creation_as(CreationKind::Window, Path::new("/socket"), NONCE, b"bad")
            .unwrap_err();
        assert_eq!(failure.effect(), Effect::Created);
        assert!(failure.created_window().is_some());
        assert!(failure.creation_receipt().is_none());
        assert!(failure.creation_evidence().is_some());
        let session = NewSession::new("work")
            .decode(Path::new("/socket"), b"123 456 %1 $2 @3\n")
            .unwrap();
        let window_args =
            NewWindow::new("literal#{name}").ordinary_arguments(&session.session_key(), NONCE);
        assert!(window_args.iter().any(|arg| arg == "literal##{name}"));
        assert!(window_args.iter().any(|arg| arg == "$2:"));
        let split_args =
            SplitPane::new(SplitDirection::Right).ordinary_arguments(session.pane(), NONCE);
        assert!(split_args.iter().any(|arg| arg == "%1"));
    }

    #[test]
    fn a_window_index_collision_retains_only_the_numeric_diagnostic() {
        let diagnostic = b"create window failed: index 7 in use\n";
        let error = Reply::new(Some(1), Vec::new(), diagnostic.len(), false)
            .ordinary_creation_as(
                crate::CreationKind::Window,
                Path::new("/socket"),
                NONCE,
                diagnostic,
            )
            .unwrap_err();
        assert!(error.to_string().contains("index 7 in use"), "{error}");
        assert!(matches!(error, Error::WindowIndexInUse { index: 7 }));
        assert_eq!(error.effect(), Effect::Unknown);
        assert!(error.creation_evidence().is_none());
    }

    #[test]
    fn a_window_receipt_precedes_index_collision_text_from_a_failed_hook() {
        let diagnostic = b"create window failed: index 7 in use\n";
        let error = Reply::new(Some(1), RECEIPT.to_vec(), diagnostic.len(), false)
            .ordinary_creation_as(
                crate::CreationKind::Window,
                Path::new("/socket"),
                NONCE,
                diagnostic,
            )
            .unwrap_err();
        assert_eq!(error.effect(), Effect::Created);
        assert!(error.created_window().is_some());
        assert!(matches!(error, Error::CreationFollowup { .. }));
        assert!(!format!("{error} {error:?}").contains("index 7"));
    }

    #[test]
    fn ambiguous_index_collision_text_does_not_change_creation_evidence() {
        for (status, stdout, diagnostic, late) in [
            (
                Some(0),
                b"".as_slice(),
                b"create window failed: index 7 in use\n".as_slice(),
                false,
            ),
            (
                Some(2),
                b"",
                b"create window failed: index 7 in use\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index 7 in use\n",
                true,
            ),
            (
                Some(1),
                b"hook output\n",
                b"create window failed: index 7 in use\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index 7 in use\nprivate-hook\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index 7 in use\r\n",
                false,
            ),
            (Some(1), b"", b"create window failed: index 7 in use", false),
            (
                Some(1),
                b"",
                b"create window failed: index -7 in use\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index +7 in use\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index 007 in use\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index 4294967296 in use\n",
                false,
            ),
            (
                Some(1),
                b"",
                b"create window failed: index private-hook in use\n",
                false,
            ),
        ] {
            let error = Reply::new(status, stdout.to_vec(), diagnostic.len(), late)
                .ordinary_creation_as(
                    crate::CreationKind::Window,
                    Path::new("/socket"),
                    NONCE,
                    diagnostic,
                )
                .unwrap_err();
            assert!(matches!(error, Error::UnconfirmedCreation { .. }));
            assert_eq!(error.effect(), Effect::Unknown);
            assert!(!format!("{error} {error:?}").contains("private-hook"));
        }
        for kind in [crate::CreationKind::Session, crate::CreationKind::Pane] {
            let diagnostic = b"create window failed: index 7 in use\n";
            let error = Reply::new(Some(1), Vec::new(), diagnostic.len(), false)
                .ordinary_creation_as(kind, Path::new("/socket"), NONCE, diagnostic)
                .unwrap_err();
            assert!(matches!(error, Error::UnconfirmedCreation { .. }));
        }
    }

    #[test]
    fn a_clean_duplicate_session_is_a_refusal_with_unknown_effect() {
        let diagnostic = b"duplicate session: work\n";
        let error = Reply::new(Some(1), Vec::new(), diagnostic.len(), false)
            .ordinary_creation_with_diagnostic(
                NewSession::new("work"),
                Path::new("/socket"),
                NONCE,
                diagnostic,
            )
            .unwrap_err();
        assert!(matches!(error, Error::SessionNameInUse));
        assert_eq!(error.effect(), Effect::Unknown);
        assert!(error.creation_receipt().is_none());
        assert!(!format!("{error:?} {error}").contains("work"));
    }

    #[test]
    fn a_normalized_native_duplicate_does_not_need_the_original_name() {
        let diagnostic = b"duplicate session: normalized_name\n";
        let error = Reply::new(Some(1), Vec::new(), diagnostic.len(), false)
            .ordinary_creation_with_diagnostic(
                NewSession::new("normalized.name"),
                Path::new("/socket"),
                NONCE,
                diagnostic,
            )
            .unwrap_err();
        assert!(matches!(error, Error::SessionNameInUse));
        assert_eq!(error.effect(), Effect::Unknown);
        assert!(!format!("{error:?} {error}").contains("normalized"));
    }

    #[test]
    fn a_receipt_precedes_duplicate_session_text_from_a_failed_hook() {
        let diagnostic = b"duplicate session: work\n";
        let error = Reply::new(Some(1), RECEIPT.to_vec(), diagnostic.len(), false)
            .ordinary_creation_with_diagnostic(
                NewSession::new("work"),
                Path::new("/socket"),
                NONCE,
                diagnostic,
            )
            .unwrap_err();
        assert_eq!(error.effect(), Effect::Created);
        assert!(error.creation_receipt().is_some());
        assert!(matches!(
            error,
            Error::CreationFollowup {
                receipt: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn ambiguous_duplicate_session_diagnostics_do_not_change_creation_evidence() {
        for (status, stdout, stderr, late) in [
            (
                Some(0),
                b"".as_slice(),
                b"duplicate session: work\n".as_slice(),
                false,
            ),
            (Some(2), b"", b"duplicate session: work\n", false),
            (Some(1), b"", b"duplicate session: work\n", true),
            (
                Some(1),
                b"hook output\n",
                b"duplicate session: work\n",
                false,
            ),
            (Some(1), b"", b"duplicate session: work\nmore\n", false),
            (Some(1), b"", b"duplicate session: work\r\n", false),
            (Some(1), b"", b"duplicate session: \n", false),
            (Some(1), b"", b"duplicate session: work", false),
        ] {
            let error = Reply::new(status, stdout.to_vec(), stderr.len(), late)
                .ordinary_creation_with_diagnostic(
                    NewSession::new("work"),
                    Path::new("/socket"),
                    NONCE,
                    stderr,
                )
                .unwrap_err();
            assert!(matches!(error, Error::UnconfirmedCreation { .. }));
            assert_eq!(error.effect(), Effect::Unknown);
        }
    }

    #[test]
    fn ordinary_creation_binds_the_projection_to_this_request() {
        let request = NewSession::new("work;")
            .environment("TOKEN", "secret;")
            .command("command;");
        let arguments = request.ordinary_arguments(NONCE);
        assert_eq!(arguments[0], "new-session");
        assert!(!arguments.iter().any(|argument| argument == "-C"));
        assert_eq!(
            arguments[4],
            "libtmux-create:abababababababababababababababab #{pid} #{start_time} #{pane_id} #{session_id} #{window_id} :end"
        );
        assert_eq!(arguments[6], "work\\;");
        assert_eq!(arguments[8], "TOKEN=secret\\;");
        assert_eq!(arguments[10], "command\\;");
        let operands = request.ordinary_operands(NONCE);
        assert_eq!(operands[7].kind(), crate::OperandKind::Sensitive);
        assert_eq!(operands[9].kind(), crate::OperandKind::Sensitive);
        assert!(!format!("{operands:?} {NONCE:?}").contains("secret"));
        assert!(!format!("{NONCE:?}").contains("abababab"));
        let receipt = creation(Some(0), RECEIPT, false).unwrap();
        assert_eq!(receipt.session().to_string(), "$2");
        assert_eq!(receipt.pane().id().to_string(), "%1");
        assert_eq!(receipt.generation().pid(), 123);
    }

    #[test]
    fn misleading_id_rows_do_not_become_receipts() {
        for output in [
            &b"123 456 %1 $2 @3\n"[..],
            &[b"123 456 %77 $88 @99\n".as_slice(), RECEIPT].concat(),
            b"libtmux-create:cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd 123 456 %1 $2 @3 :end\n",
            b"libtmux-create:abababababababababababababababab 123 456 %1 $2 @3\n",
            b"libtmux-create:abababababababababababababababab 123 456 %1 $2 @3 :end",
        ] {
            let error = creation(Some(0), output, false).unwrap_err();
            assert!(matches!(error, Error::UnconfirmedCreation { .. }));
            assert_eq!(error.effect(), Effect::Unknown);
        }
    }

    #[test]
    fn duplicate_nonce_is_ambiguous_even_after_a_well_formed_receipt() {
        for output in [
            [RECEIPT, RECEIPT].concat(),
            [RECEIPT, b"hook echoed abababababababababababababababab\n"].concat(),
            [RECEIPT, b"libtmux-create:abababababababababababababababab"].concat(),
        ] {
            assert_eq!(
                creation(Some(0), &output, false).unwrap_err().effect(),
                Effect::Unknown
            );
            assert!(matches!(
                Reply::interrupted_ordinary_creation(
                    Path::new("/socket"),
                    NONCE,
                    &output,
                    Error::Deadline
                ),
                Error::Deadline
            ));
        }
    }

    #[test]
    fn hook_output_is_separate_from_the_initial_receipt() {
        let output = [RECEIPT, b"123 456 %77 $88 @99\nprivate-hook\n"].concat();
        let receipt = creation(Some(0), &output, false).unwrap();
        assert_eq!(receipt.session().to_string(), "$2");
        for (status, late) in [(Some(1), false), (None, false), (Some(1), true)] {
            let error = creation(status, &output, late).unwrap_err();
            assert_eq!(error.effect(), Effect::Created);
            assert!(!format!("{error} {error:?}").contains("private-hook"));
            assert!(matches!(
                error,
                Error::CreationFollowup { receipt: Some(receipt), status: found, late: observed }
                    if found == status && observed == late && receipt.session().to_string() == "$2"
            ));
        }
        assert!(matches!(
            creation(Some(0), &output, true),
            Err(Error::LateCreation { receipt: Some(_) })
        ));
    }

    #[test]
    fn interrupted_receipts_preserve_cause_and_cleanup_evidence() {
        let output = [RECEIPT, b"private partial hook"].concat();
        let interrupted = Reply::interrupted_ordinary_creation(
            Path::new("/socket"),
            NONCE,
            &output,
            Error::Deadline,
        );
        let error = supervision::after_cleanup::<()>(interrupted, None);
        assert_eq!(error.effect(), Effect::Created);
        assert!(!format!("{error} {error:?}").contains("private partial hook"));
        let Error::CleanupPending(primary) = error else {
            panic!("missing cleanup context")
        };
        assert!(matches!(
            *primary,
            Error::CreationInterrupted { receipt, source }
                if receipt.window().to_string() == "@3" && matches!(*source, Error::Deadline)
        ));
        for fragment in [
            &b""[..],
            b"123 456 %1 $2 @3\n",
            b"libtmux-create:abababababababababababababababab 123 456 %1 $2 @3 :end",
            b"libtmux-create:abababababababababababababababab unreadable :end\n",
        ] {
            assert!(matches!(
                Reply::interrupted_ordinary_creation(
                    Path::new("/socket"),
                    NONCE,
                    fragment,
                    Error::Cancelled
                ),
                Error::Cancelled
            ));
        }
    }

    #[test]
    fn malformed_stamped_receipts_leave_creation_unknown_without_payload_bytes() {
        let output = b"libtmux-create:abababababababababababababababab private-receipt :end\n";
        let error = creation(Some(0), output, false).unwrap_err();
        assert!(matches!(error, Error::AfterCreate));
        assert_eq!(error.effect(), Effect::Unknown);
        assert!(error.creation_receipt().is_none());
        for (status, late) in [(Some(0), true), (Some(1), false)] {
            let error = creation(status, output, late).unwrap_err();
            assert_eq!(error.effect(), Effect::Unknown);
            assert!(error.creation_receipt().is_none());
            assert!(!format!("{error} {error:?}").contains("private-receipt"));
        }
    }
}
