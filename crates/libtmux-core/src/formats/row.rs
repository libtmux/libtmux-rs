use std::fmt;
use std::ops::Range;

use super::plan::{FormatPlan, TransportDialect};
use super::{DecoderKind, FormatDescriptor, ListProfile};
use crate::TmuxText;

/// Bytes that `#{q:}` prefixes with a backslash.
///
/// This is tmux's `format_quote_shell` set. None of these bytes is an octal
/// digit or one of the letters `vis` emits, so the two escaping layers below
/// compose into one unambiguous grammar.
///
/// `{`, `}`, `\n` and `\t` joined the set in 3.8. No earlier release
/// escapes them, so accepting them here is a safe superset on every version --
/// no `since::` gate needed.
pub(super) const QUOTE_SHELL_SPECIALS: &[u8] = b"|&;<>()$`\\\"'*?[# =%{}\n\t";

/// The field separator a format plan's template renders between values.
///
/// Not `%`: `display-message` expands its template through `strftime` before
/// `format_expand`, and a template free of `%` skips that pass entirely
/// (`format.c`'s `strchr(fmt, '%') != NULL` guard). `=` is in
/// `QUOTE_SHELL_SPECIALS`, so `#{q:}` still escapes it inside a value.
pub const FIELD_SEPARATOR: u8 = b'=';

impl FormatPlan {
    /// Parse raw tmux stdout into immutable byte-preserving rows.
    ///
    /// NUL rejection stays at this framing boundary because [`TmuxText`]
    /// intentionally remains a general byte container outside tmux parsing.
    pub fn parse_rows(&self, stdout: &[u8]) -> Result<Vec<ParsedRow>, FormatCodecError> {
        self.parse_marked_rows(stdout, b"", None)
    }

    pub(crate) fn parse_marked_rows(
        &self,
        stdout: &[u8],
        marker: &[u8],
        marker_field: Option<&'static str>,
    ) -> Result<Vec<ParsedRow>, FormatCodecError> {
        let mut cursor = 0;
        let mut row = 0;
        let mut parsed = Vec::new();

        while cursor < stdout.len() {
            if !stdout[cursor..].starts_with(marker) {
                return Err(FormatCodecError::row_mismatch(
                    row,
                    None,
                    marker_field,
                    Some(cursor),
                ));
            }
            cursor += marker.len();
            parsed.push(self.parse_row(stdout, &mut cursor, row)?);
            row += 1;
        }

        Ok(parsed)
    }

    /// Parse one complete row while advancing the shared raw cursor.
    fn parse_row(
        &self,
        stdout: &[u8],
        cursor: &mut usize,
        row: usize,
    ) -> Result<ParsedRow, FormatCodecError> {
        let mut bytes = Vec::new();
        let mut slots = Vec::with_capacity(self.descriptors.len());
        let mut final_descriptor = self.baseline;
        let mut final_field = 0;

        for (field, descriptor) in self.descriptors.iter().copied().enumerate() {
            final_descriptor = descriptor;
            final_field = field;
            slots.push(Self::parse_field(
                stdout,
                cursor,
                row,
                field,
                descriptor,
                self.dialect,
                &mut bytes,
            )?);
        }

        Self::consume_row_terminator(stdout, cursor, row, final_field, final_descriptor)?;
        Ok(ParsedRow {
            row,
            bytes: bytes.into_boxed_slice(),
            slots: slots.into_boxed_slice(),
        })
    }

    /// Parse one field into the row's shared unescaped buffer.
    fn parse_field(
        stdout: &[u8],
        cursor: &mut usize,
        row: usize,
        field: usize,
        descriptor: &'static FormatDescriptor,
        dialect: TransportDialect,
        bytes: &mut Vec<u8>,
    ) -> Result<SlotMeta, FormatCodecError> {
        let raw_start = *cursor;
        let range_start = bytes.len();

        loop {
            let Some(byte) = stdout.get(*cursor).copied() else {
                return Err(FormatCodecError::framing(
                    FormatCodecErrorKind::MissingFieldTerminator,
                    FormatCodecPhase::Field,
                    row,
                    field,
                    descriptor,
                    stdout.len(),
                ));
            };

            if byte == 0 {
                return Err(FormatCodecError::framing(
                    FormatCodecErrorKind::EmbeddedNul,
                    FormatCodecPhase::Field,
                    row,
                    field,
                    descriptor,
                    *cursor,
                ));
            }

            if byte == b'\\' {
                *cursor += 1;
                Self::decode_escape(stdout, cursor, dialect, bytes, |kind, offset| {
                    FormatCodecError::framing(
                        kind,
                        FormatCodecPhase::Escape,
                        row,
                        field,
                        descriptor,
                        offset,
                    )
                })?;
            } else if byte == FIELD_SEPARATOR {
                *cursor += 1;
                return Ok(SlotMeta {
                    descriptor,
                    range: range_start..bytes.len(),
                    raw_start,
                });
            } else {
                bytes.push(byte);
                *cursor += 1;
            }
        }
    }

    /// Decode one escape sequence with `cursor` already past its backslash.
    ///
    /// Both dialects accept the `#{q:}` set. Only [`TransportDialect::Vis`]
    /// additionally accepts the `vis` escapes, so output from the other
    /// dialect fails here instead of decoding into different bytes.
    fn decode_escape(
        stdout: &[u8],
        cursor: &mut usize,
        dialect: TransportDialect,
        bytes: &mut Vec<u8>,
        framing: impl Fn(FormatCodecErrorKind, usize) -> FormatCodecError,
    ) -> Result<(), FormatCodecError> {
        let Some(escaped) = stdout.get(*cursor).copied() else {
            return Err(framing(FormatCodecErrorKind::DanglingEscape, stdout.len()));
        };
        if escaped == 0 {
            return Err(framing(FormatCodecErrorKind::EmbeddedNul, *cursor));
        }

        // tmux 3.4's outer vis pass adds a second backslash to the one q
        // already put before a variable-shaped dollar. q doubles literal
        // backslashes, so this pair ends an even run only on that wire.
        if dialect == TransportDialect::Vis
            && escaped == b'\\'
            && stdout.get(*cursor + 1) == Some(&b'$')
            && super::starts_variable(stdout.get(*cursor + 2).copied())
        {
            bytes.push(b'$');
            *cursor += 2;
            return Ok(());
        }

        if QUOTE_SHELL_SPECIALS.contains(&escaped) {
            bytes.push(escaped);
            *cursor += 1;
            return Ok(());
        }

        if dialect == TransportDialect::RawQ {
            return Err(framing(FormatCodecErrorKind::InvalidEscape, *cursor));
        }

        if let Some(control) = vis_cstyle_byte(escaped) {
            bytes.push(control);
            *cursor += 1;
            return Ok(());
        }

        // `vis` renders every remaining byte as three octal digits, so the
        // leading digit never exceeds the 0o377 upper bound of one byte.
        if !matches!(escaped, b'0'..=b'3') {
            return Err(framing(FormatCodecErrorKind::InvalidEscape, *cursor));
        }
        let Some(digits) = stdout.get(*cursor..*cursor + 3) else {
            return Err(framing(FormatCodecErrorKind::DanglingEscape, stdout.len()));
        };
        let Some(value) = decode_octal_escape(digits) else {
            return Err(framing(FormatCodecErrorKind::InvalidEscape, *cursor));
        };
        if value == 0 {
            return Err(framing(FormatCodecErrorKind::EmbeddedNul, *cursor));
        }

        bytes.push(value);
        *cursor += 3;
        Ok(())
    }

    /// Require the exact LF following the final planned field.
    fn consume_row_terminator(
        stdout: &[u8],
        cursor: &mut usize,
        row: usize,
        field: usize,
        descriptor: &'static FormatDescriptor,
    ) -> Result<(), FormatCodecError> {
        let Some(terminator) = stdout.get(*cursor).copied() else {
            return Err(FormatCodecError::framing(
                FormatCodecErrorKind::MissingRowLf,
                FormatCodecPhase::RowTerminator,
                row,
                field,
                descriptor,
                stdout.len(),
            ));
        };

        if terminator == 0 {
            return Err(FormatCodecError::framing(
                FormatCodecErrorKind::EmbeddedNul,
                FormatCodecPhase::RowTerminator,
                row,
                field,
                descriptor,
                *cursor,
            ));
        }
        if terminator != b'\n' {
            return Err(FormatCodecError::framing(
                FormatCodecErrorKind::UnexpectedRowTerminator,
                FormatCodecPhase::RowTerminator,
                row,
                field,
                descriptor,
                *cursor,
            ));
        }

        *cursor += 1;
        Ok(())
    }
}

/// Map a `VIS_CSTYLE` letter to the byte it encodes.
///
/// Only the letters reachable under tmux's flags are accepted. `VIS_NL`,
/// `VIS_TAB`, and `VIS_SP` are unset, so newline, tab, and space stay literal
/// and their `\n`, `\t`, and `\s` forms never appear. `\0` is absent because a
/// tmux format value cannot carry NUL.
const fn vis_cstyle_byte(letter: u8) -> Option<u8> {
    match letter {
        b'a' => Some(0x07),
        b'b' => Some(0x08),
        b'v' => Some(0x0b),
        b'f' => Some(0x0c),
        b'r' => Some(0x0d),
        _ => None,
    }
}

/// Write `value` as tmux prints `#{q:value}`: a backslash before each byte of
/// `escaped`, then, for [`TransportDialect::Vis`], `VIS_OCTAL|VIS_CSTYLE|
/// VIS_NOSLASH` over the result.
///
/// Written from tmux's side rather than from the decoder's constants, so a
/// round trip through it checks the decoder against tmux.
#[cfg(any(test, feature = "unstable-fuzzing"))]
pub(super) fn encode_like_tmux(
    value: &[u8],
    escaped: &[u8],
    dialect: TransportDialect,
    wire: &mut Vec<u8>,
) {
    for &byte in value {
        if escaped.contains(&byte) {
            wire.extend_from_slice(&[b'\\', byte]);
        } else if dialect == TransportDialect::RawQ
            // `isvisible` keeps printable ASCII, space, tab, and newline.
            || byte.is_ascii_graphic()
            || matches!(byte, b' ' | b'\t' | b'\n')
        {
            wire.push(byte);
        } else if let Some(letter) = [
            (0x07, b'a'),
            (0x08, b'b'),
            (0x0b, b'v'),
            (0x0c, b'f'),
            (0x0d, b'r'),
        ]
        .into_iter()
        .find_map(|(control, letter)| (byte == control).then_some(letter))
        {
            wire.extend_from_slice(&[b'\\', letter]);
        } else {
            wire.extend_from_slice(&[
                b'\\',
                b'0' + (byte >> 6),
                b'0' + ((byte >> 3) & 0o7),
                b'0' + (byte & 0o7),
            ]);
        }
    }
}

/// Decode exactly three octal digits into one byte.
fn decode_octal_escape(digits: &[u8]) -> Option<u8> {
    let mut value: u8 = 0;
    for digit in digits {
        let place = digit.checked_sub(b'0').filter(|place| *place < 8)?;
        value = value.checked_mul(8)?.checked_add(place)?;
    }
    Some(value)
}

/// Scalar category of a private format codec failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatCodecErrorKind {
    /// A test-only descriptor plan was empty.
    EmptyPlan,
    /// A field reached EOF without an unescaped percent.
    MissingFieldTerminator,
    /// A backslash was the final raw byte, or an octal escape was truncated.
    DanglingEscape,
    /// An escape sequence is not produced by the plan's transport dialect.
    InvalidEscape,
    /// A parsed row did not end with LF.
    MissingRowLf,
    /// A byte other than LF followed the final field.
    UnexpectedRowTerminator,
    /// Raw tmux output contained NUL.
    EmbeddedNul,
    /// An ASCII descriptor contained a non-ASCII byte.
    NonAscii,
    /// Descriptor cannot be resolved by the requested list profile.
    ScopeInapplicable,
    /// Explicit projection repeated a nonbaseline descriptor.
    DuplicateDescriptor,
    /// A required selected field was empty.
    RequiredFieldEmpty,
    /// Typed decoder rejected a selected value.
    InvalidValue,
    /// A row and plan did not share the same ordered selection.
    PlanRowMismatch,
}

/// Parser or decoder phase in which a codec failure occurred.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatCodecPhase {
    /// Plan construction.
    Plan,
    /// Ordinary field scanning.
    Field,
    /// Byte following a field escape.
    Escape,
    /// Byte following the final field terminator.
    RowTerminator,
    /// Primitive slot decoding.
    Decode,
}

const HAS_ROW: u8 = 1 << 0;
const HAS_FIELD: u8 = 1 << 1;
const HAS_OFFSET: u8 = 1 << 2;

/// Coordinates of a field or row that failed to decode.
///
/// The diagnostic reports zero-based rows, fields and byte offsets when
/// available. It names the field without including any of the input bytes.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, Error, SessionSnapshot, SnapshotList, TmuxVersion};
///
/// let version = TmuxVersion::parse_output(b"tmux 3.4\n")?;
/// let request = SnapshotList::<SessionSnapshot>::new(&version, CreationNonce::from_bytes([0; 16]));
/// let error = request.decode(Some(0), b"unrelated output\n", 0, false).unwrap_err();
/// let Error::SnapshotRow(detail) = error else { panic!("expected a malformed row") };
/// assert_eq!(detail.row(), Some(0));
/// assert!(!detail.to_string().contains("unrelated output"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct FormatCodecError {
    /// Stable error category.
    kind: FormatCodecErrorKind,
    /// State in which the error was detected.
    phase: FormatCodecPhase,
    /// Presence bitmask for scalar `row`, `field`, and `offset` coordinates.
    present: u8,
    /// Zero-based row coordinate when `HAS_ROW` is set (`0` otherwise).
    row: usize,
    /// Zero-based field coordinate when `HAS_FIELD` is set (`0` otherwise).
    field: usize,
    /// Trusted static descriptor name when available.
    field_name: Option<&'static str>,
    /// Expected primitive decoder for decode errors only.
    expected: Option<DecoderKind>,
    /// Absolute raw stdout offset when `HAS_OFFSET` is set (`0` otherwise).
    offset: usize,
    /// List profile for plan-level failures when available.
    profile: Option<ListProfile>,
}

impl FormatCodecError {
    /// Construct an empty-plan error without row metadata.
    #[cfg(any(test, feature = "conformance"))]
    pub(super) const fn empty_plan() -> Self {
        Self {
            kind: FormatCodecErrorKind::EmptyPlan,
            phase: FormatCodecPhase::Plan,
            present: 0,
            row: 0,
            field: 0,
            field_name: None,
            expected: None,
            offset: 0,
            profile: None,
        }
    }

    /// Construct a trusted-static plan error.
    pub(super) const fn plan(
        kind: FormatCodecErrorKind,
        descriptor: &'static FormatDescriptor,
        profile: ListProfile,
    ) -> Self {
        Self {
            kind,
            phase: FormatCodecPhase::Plan,
            present: 0,
            row: 0,
            field: 0,
            field_name: Some(descriptor.name),
            expected: None,
            offset: 0,
            profile: Some(profile),
        }
    }

    /// Construct a framing error from trusted coordinates only.
    const fn framing(
        kind: FormatCodecErrorKind,
        phase: FormatCodecPhase,
        row: usize,
        field: usize,
        descriptor: &'static FormatDescriptor,
        offset: usize,
    ) -> Self {
        Self {
            kind,
            phase,
            present: HAS_ROW | HAS_FIELD | HAS_OFFSET,
            row,
            field,
            field_name: Some(descriptor.name),
            expected: None,
            offset,
            profile: None,
        }
    }

    /// Construct a failure in a field named outside the catalog.
    #[must_use]
    pub const fn uncatalogued(
        kind: FormatCodecErrorKind,
        phase: FormatCodecPhase,
        row: usize,
        field: usize,
        field_name: &'static str,
        offset: Option<usize>,
    ) -> Self {
        let (has_offset, offset_value) = match offset {
            Some(value) => (HAS_OFFSET, value),
            None => (0, 0),
        };
        Self {
            kind,
            phase,
            present: HAS_ROW | HAS_FIELD | has_offset,
            row,
            field,
            field_name: Some(field_name),
            expected: None,
            offset: offset_value,
            profile: None,
        }
    }

    /// Construct an ASCII decoder failure from slot coordinates only.
    #[cfg(test)]
    const fn non_ascii(slot: &ParsedSlot<'_>) -> Self {
        Self {
            kind: FormatCodecErrorKind::NonAscii,
            phase: FormatCodecPhase::Decode,
            present: HAS_ROW | HAS_FIELD | HAS_OFFSET,
            row: slot.row,
            field: slot.field,
            field_name: Some(slot.descriptor.name),
            expected: Some(DecoderKind::Ascii),
            offset: slot.raw_start,
            profile: None,
        }
    }

    /// Construct a typed decoder or required-empty failure.
    #[must_use]
    pub const fn typed(kind: FormatCodecErrorKind, slot: &ParsedSlot<'_>) -> Self {
        Self {
            kind,
            phase: FormatCodecPhase::Decode,
            present: HAS_ROW | HAS_FIELD | HAS_OFFSET,
            row: slot.row,
            field: slot.field,
            field_name: Some(slot.descriptor.name),
            expected: Some(slot.descriptor.decoder),
            offset: slot.raw_start,
            profile: None,
        }
    }

    /// Construct a structural row mismatch from scalar coordinates.
    #[must_use]
    pub const fn row_mismatch(
        row: usize,
        field: Option<usize>,
        field_name: Option<&'static str>,
        offset: Option<usize>,
    ) -> Self {
        let (has_field, field_value) = match field {
            Some(value) => (HAS_FIELD, value),
            None => (0, 0),
        };
        let (has_offset, offset_value) = match offset {
            Some(value) => (HAS_OFFSET, value),
            None => (0, 0),
        };
        Self {
            kind: FormatCodecErrorKind::PlanRowMismatch,
            phase: FormatCodecPhase::Decode,
            present: HAS_ROW | has_field | has_offset,
            row,
            field: field_value,
            field_name,
            expected: None,
            offset: offset_value,
            profile: None,
        }
    }

    /// Construct a purpose or placement mismatch.
    #[must_use]
    pub const fn purpose_mismatch(profile: ListProfile, row: usize) -> Self {
        Self {
            kind: FormatCodecErrorKind::PlanRowMismatch,
            phase: FormatCodecPhase::Decode,
            present: HAS_ROW,
            row,
            field: 0,
            field_name: None,
            expected: None,
            offset: 0,
            profile: Some(profile),
        }
    }

    /// Return the stable error category.
    #[must_use]
    pub const fn kind(&self) -> FormatCodecErrorKind {
        self.kind
    }

    /// Return the parser or decoder phase.
    #[must_use]
    pub const fn phase(&self) -> FormatCodecPhase {
        self.phase
    }

    /// Return the zero-based row coordinate.
    #[must_use]
    pub const fn row(&self) -> Option<usize> {
        if self.present & HAS_ROW != 0 {
            Some(self.row)
        } else {
            None
        }
    }

    /// Return the zero-based field coordinate.
    #[must_use]
    pub const fn field(&self) -> Option<usize> {
        if self.present & HAS_FIELD != 0 {
            Some(self.field)
        } else {
            None
        }
    }

    /// Return the trusted static field name.
    #[must_use]
    pub const fn field_name(&self) -> Option<&'static str> {
        self.field_name
    }

    /// Return the expected decoder when decoding failed.
    #[must_use]
    pub const fn expected(&self) -> Option<DecoderKind> {
        self.expected
    }

    /// Return the absolute raw stdout offset.
    #[must_use]
    pub const fn offset(&self) -> Option<usize> {
        if self.present & HAS_OFFSET != 0 {
            Some(self.offset)
        } else {
            None
        }
    }

    /// Return the implicated list profile.
    #[must_use]
    pub const fn profile(&self) -> Option<ListProfile> {
        self.profile
    }
}

impl fmt::Debug for FormatCodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FormatCodecError")
            .field("kind", &self.kind)
            .field("phase", &self.phase)
            .field("row", &self.row())
            .field("field", &self.field())
            .field("field_name", &self.field_name)
            .field("expected", &self.expected)
            .field("offset", &self.offset())
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for FormatCodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            FormatCodecErrorKind::EmptyPlan => "empty plan",
            FormatCodecErrorKind::MissingFieldTerminator => "missing field terminator",
            FormatCodecErrorKind::DanglingEscape => "dangling escape",
            FormatCodecErrorKind::InvalidEscape => "invalid escape",
            FormatCodecErrorKind::MissingRowLf => "missing row LF",
            FormatCodecErrorKind::UnexpectedRowTerminator => "unexpected row terminator",
            FormatCodecErrorKind::EmbeddedNul => "embedded NUL",
            FormatCodecErrorKind::NonAscii => "non-ASCII field",
            FormatCodecErrorKind::ScopeInapplicable => "scope inapplicable",
            FormatCodecErrorKind::DuplicateDescriptor => "duplicate descriptor",
            FormatCodecErrorKind::RequiredFieldEmpty => "required field empty",
            FormatCodecErrorKind::InvalidValue => "invalid value",
            FormatCodecErrorKind::PlanRowMismatch => "plan row mismatch",
        };
        formatter.write_str(kind)?;
        if let Some(row) = self.row() {
            write!(formatter, " at row {row}")?;
        }
        if let Some(field) = self.field() {
            write!(formatter, ", field {field}")?;
        }
        if let Some(name) = self.field_name {
            write!(formatter, " ({name})")?;
        }
        if let Some(offset) = self.offset() {
            write!(formatter, ", byte {offset}")?;
        }
        Ok(())
    }
}

impl std::error::Error for FormatCodecError {}

/// One parsed row backed by a single owned unescaped byte buffer.
pub struct ParsedRow {
    /// Zero-based row coordinate in raw stdout.
    row: usize,
    /// Shared unescaped payload storage for every slot in this row.
    bytes: Box<[u8]>,
    /// Descriptor, range, and raw-offset coordinates in plan order.
    slots: Box<[SlotMeta]>,
}

/// Coordinates for one slot within a parsed row.
struct SlotMeta {
    /// Trusted descriptor selected by the plan.
    descriptor: &'static FormatDescriptor,
    /// Unescaped byte range within the row's shared buffer.
    range: Range<usize>,
    /// Absolute raw stdout offset before q-unescaping shortened the field.
    raw_start: usize,
}

/// Borrowed view of one parsed format slot.
#[derive(Clone, Copy)]
pub struct ParsedSlot<'row> {
    /// Trusted descriptor selected by the plan.
    descriptor: &'static FormatDescriptor,
    /// Exact unescaped bytes borrowed from shared row storage.
    bytes: &'row [u8],
    /// Zero-based row coordinate.
    row: usize,
    /// Zero-based field coordinate.
    field: usize,
    /// Absolute raw stdout offset, distinct from the unescaped row range.
    raw_start: usize,
}

impl ParsedRow {
    /// Return the zero-based source row coordinate.
    #[must_use]
    pub const fn row(&self) -> usize {
        self.row
    }

    /// Borrow one selected slot by its monotonic coordinate.
    #[must_use]
    pub fn slot(&self, field: usize) -> Option<ParsedSlot<'_>> {
        self.slots.get(field).map(|slot| ParsedSlot {
            descriptor: slot.descriptor,
            bytes: &self.bytes[slot.range.clone()],
            row: self.row,
            field,
            raw_start: slot.raw_start,
        })
    }

    /// Return the number of selected slots.
    #[must_use]
    pub const fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Borrow every slot in plan order.
    pub fn slots(&self) -> impl ExactSizeIterator<Item = ParsedSlot<'_>> + '_ {
        self.slots
            .iter()
            .enumerate()
            .map(|(field, slot)| ParsedSlot {
                descriptor: slot.descriptor,
                bytes: &self.bytes[slot.range.clone()],
                row: self.row,
                field,
                raw_start: slot.raw_start,
            })
    }
}

impl<'row> ParsedSlot<'row> {
    /// Return the trusted descriptor for this slot.
    #[must_use]
    pub const fn descriptor(&self) -> &'static FormatDescriptor {
        self.descriptor
    }

    /// Return the exact unescaped bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &'row [u8] {
        self.bytes
    }

    /// Return the zero-based selected-slot coordinate.
    #[must_use]
    pub const fn field(&self) -> usize {
        self.field
    }

    /// Return the absolute raw slot-start offset.
    #[must_use]
    pub const fn raw_start(&self) -> usize {
        self.raw_start
    }
}

/// Decode an ASCII slot without assigning higher-level field semantics.
#[cfg(test)]
pub(crate) fn decode_ascii(slot: ParsedSlot<'_>) -> Result<&str, FormatCodecError> {
    if !slot.as_bytes().is_ascii() {
        return Err(FormatCodecError::non_ascii(&slot));
    }

    match std::str::from_utf8(slot.as_bytes()) {
        Ok(text) => Ok(text),
        Err(_) => Err(FormatCodecError::non_ascii(&slot)),
    }
}

/// Copy a text slot into an exact byte-preserving public value.
#[must_use]
pub fn decode_text(slot: ParsedSlot<'_>) -> TmuxText {
    TmuxText::from_bytes(slot.as_bytes())
}

/// Split output of a template naming formats the catalog does not carry.
///
/// Each of `names` was rendered `#{q:name}` or bare, followed by
/// [`FIELD_SEPARATOR`], and each row ends with LF, as in a plan's template.
/// Escapes decode as a plan's do in `dialect`. A row that does not frame
/// fails the whole listing: nothing is skipped.
pub fn split_quoted_rows<const N: usize>(
    stdout: &[u8],
    names: [&'static str; N],
    dialect: TransportDialect,
) -> Result<Vec<[Vec<u8>; N]>, FormatCodecError> {
    let mut cursor = 0;
    let mut rows = Vec::new();

    while cursor < stdout.len() {
        let row = rows.len();
        let mut fields: [Vec<u8>; N] = std::array::from_fn(|_| Vec::new());
        for (field, (bytes, name)) in fields.iter_mut().zip(names).enumerate() {
            let error = |kind, phase, offset| {
                FormatCodecError::uncatalogued(kind, phase, row, field, name, Some(offset))
            };
            loop {
                let offset = cursor;
                let Some(byte) = stdout.get(cursor).copied() else {
                    return Err(error(
                        FormatCodecErrorKind::MissingFieldTerminator,
                        FormatCodecPhase::Field,
                        offset,
                    ));
                };
                cursor += 1;
                match byte {
                    0 => {
                        return Err(error(
                            FormatCodecErrorKind::EmbeddedNul,
                            FormatCodecPhase::Field,
                            offset,
                        ));
                    }
                    FIELD_SEPARATOR => break,
                    b'\\' => FormatPlan::decode_escape(
                        stdout,
                        &mut cursor,
                        dialect,
                        bytes,
                        |kind, offset| error(kind, FormatCodecPhase::Escape, offset),
                    )?,
                    _ => bytes.push(byte),
                }
            }
        }

        let last = N.saturating_sub(1);
        let terminator = |kind| {
            FormatCodecError::uncatalogued(
                kind,
                FormatCodecPhase::RowTerminator,
                row,
                last,
                names.get(last).copied().unwrap_or_default(),
                Some(cursor),
            )
        };
        match stdout.get(cursor) {
            Some(b'\n') => cursor += 1,
            Some(_) => return Err(terminator(FormatCodecErrorKind::UnexpectedRowTerminator)),
            None => return Err(terminator(FormatCodecErrorKind::MissingRowLf)),
        }
        rows.push(fields);
    }

    Ok(rows)
}

impl fmt::Debug for ParsedRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedRow")
            .field("row", &self.row)
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ParsedSlot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedSlot")
            .field("field", &self.field)
            .field("name", &self.descriptor.name())
            .finish_non_exhaustive()
    }
}
