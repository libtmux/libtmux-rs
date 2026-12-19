use std::borrow::{Borrow, Cow};
use std::fmt::{self, Write as _};

/// Immutable text bytes returned by tmux.
///
/// `TmuxText` preserves bytes exactly. Callers choose whether to inspect the
/// raw bytes, require UTF-8, or decode lossily via [`Self::to_string_lossy`]
/// or zero-allocation [`Self::display_lossy`].
/// [`AsRef<[u8]>`] borrows those bytes, including invalid UTF-8, so accessor
/// results can be passed directly to byte-oriented name lookups.
///
/// [`fmt::Debug`] stays strictly redacted (`TmuxText(<redacted>)`) so tracing
/// or logging handles never leaks terminal contents or byte lengths. Opt in
/// explicitly with [`Self::debug_unredacted`] when escaped byte diagnostics are
/// intended.
///
/// # Examples
///
/// ```
/// use libtmux_core::TmuxText;
///
/// let borrowed = TmuxText::from("session");
/// let owned = TmuxText::from(String::from("window"));
/// let bytes = TmuxText::from(vec![b'p', 0xff]);
///
/// assert_eq!(borrowed.as_bytes(), b"session");
/// assert_eq!(owned.as_bytes(), b"window");
/// assert_eq!(bytes.as_bytes(), [b'p', 0xff]);
/// assert_eq!(format!("{}", bytes.display_lossy()), "p\u{fffd}");
/// ```
#[derive(Clone, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TmuxText {
    bytes: Vec<u8>,
}

/// Borrowing lossy [`fmt::Display`] wrapper returned by [`TmuxText::display_lossy`].
///
/// Replaces each invalid UTF-8 byte sequence with the Unicode replacement
/// character (`\u{FFFD}`) without heap allocation and honours standard
/// formatter width, alignment, fill, and precision arguments.
///
/// [`fmt::Debug`] stays redacted (`DisplayLossy(<redacted>)`) so accidentally
/// logging a wrapper value with `{:?}` never leaks terminal contents.
///
/// # Examples
///
/// ```
/// use libtmux_core::{DisplayLossy, TmuxText};
///
/// let text = TmuxText::from_bytes([b'a', 0xff, b'b']);
/// let display: DisplayLossy<'_> = text.display_lossy();
/// assert_eq!(format!("{display}"), "a\u{fffd}b");
/// assert_eq!(format!("{display:*>5}"), "**a\u{fffd}b");
/// assert_eq!(format!("{display:?}"), "DisplayLossy(<redacted>)");
/// ```
#[derive(Clone, Copy)]
pub struct DisplayLossy<'a> {
    bytes: &'a [u8],
}

/// Borrowing escaped byte formatter returned by [`TmuxText::debug_unredacted`].
///
/// Wraps the formatted output in double quotes and renders `\0`, `\t`, `\r`,
/// `\n`, `\\`, and `\"` with standard escapes, ASCII control bytes (`0x01..=0x1f`,
/// `0x7f`) and invalid UTF-8 bytes as `\xNN`, and non-ASCII Unicode controls
/// via [`char::escape_debug`]. Valid UTF-8 replacement characters (`\u{FFFD}`)
/// render directly so they stay distinct from invalid UTF-8 byte sequences.
///
/// [`TmuxText`]'s own [`fmt::Debug`] stays redacted as `TmuxText(<redacted>)`.
///
/// # Examples
///
/// ```
/// use libtmux_core::{DebugUnredacted, TmuxText};
///
/// let text = TmuxText::from_bytes([b'a', 0, b'\x1b', 0xff]);
/// let unredacted: DebugUnredacted<'_> = text.debug_unredacted();
/// assert_eq!(format!("{unredacted}"), r#""a\0\x1b\xff""#);
/// assert_eq!(format!("{unredacted:?}"), r#""a\0\x1b\xff""#);
/// ```
#[derive(Clone, Copy)]
pub struct DebugUnredacted<'a> {
    bytes: &'a [u8],
}

impl TmuxText {
    /// Construct a value without validating or changing its bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes(vec![0, 0xff]);
    /// assert_eq!(text.as_bytes(), [0, 0xff]);
    /// ```
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
        }
    }

    /// Return the exact stored bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes(vec![b'a', 0xff]);
    /// assert_eq!(text.as_bytes(), [b'a', 0xff]);
    /// ```
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Return the byte length of the stored text.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes([b'a', 0xff]);
    /// assert_eq!(text.len(), 2);
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Return `true` when the stored text contains zero bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// assert!(TmuxText::from("").is_empty());
    /// assert!(!TmuxText::from("ready").is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Borrow the stored bytes as UTF-8.
    ///
    /// # Errors
    ///
    /// Returns [`std::str::Utf8Error`] when the stored bytes are not valid
    /// UTF-8.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from("session");
    /// assert_eq!(text.as_str(), Ok("session"));
    /// ```
    pub fn as_str(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.bytes)
    }

    /// Decode the stored bytes with replacement characters for invalid UTF-8.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes(vec![b'a', 0xff]);
    /// assert_eq!(text.to_string_lossy(), "a\u{fffd}");
    /// ```
    #[must_use]
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.bytes)
    }

    /// Borrow a zero-allocation lossy [`fmt::Display`] view of these bytes.
    ///
    /// Invalid UTF-8 sequences render as `\u{FFFD}` without allocating a
    /// [`String`]. The returned [`DisplayLossy`] keeps [`fmt::Debug`] redacted.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes([b'o', b'k', 0xff]);
    /// assert_eq!(format!("{}", text.display_lossy()), "ok\u{fffd}");
    /// ```
    #[must_use]
    pub fn display_lossy(&self) -> DisplayLossy<'_> {
        DisplayLossy { bytes: &self.bytes }
    }

    /// Borrow an opt-in escaped byte formatter for diagnostics.
    ///
    /// [`TmuxText`]'s default [`fmt::Debug`] remains `TmuxText(<redacted>)`;
    /// call this helper explicitly when you intend to print escaped bytes,
    /// control characters, and `\xNN` non-UTF-8 octets.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes([b'h', b'i', b'\n', 0xff]);
    /// assert_eq!(format!("{text:?}"), "TmuxText(<redacted>)");
    /// assert_eq!(format!("{:?}", text.debug_unredacted()), r#""hi\n\xff""#);
    /// ```
    #[must_use]
    pub fn debug_unredacted(&self) -> DebugUnredacted<'_> {
        DebugUnredacted { bytes: &self.bytes }
    }

    /// Interpret these bytes as a tmux flag.
    ///
    /// tmux writes flags as `on` and `off`, and accepts `yes` and `no` for
    /// some. Anything else returns `None` rather than guessing, because an
    /// option holding arbitrary text is not a flag.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// assert_eq!(TmuxText::from("on").as_flag(), Some(true));
    /// assert_eq!(TmuxText::from("off").as_flag(), Some(false));
    /// assert_eq!(TmuxText::from("sometimes").as_flag(), None);
    /// ```
    #[must_use]
    pub fn as_flag(&self) -> Option<bool> {
        match self.as_bytes() {
            b"on" | b"yes" | b"1" => Some(true),
            b"off" | b"no" | b"0" => Some(false),
            _ => None,
        }
    }

    /// Parse these bytes as any type that reads from a string.
    ///
    /// Returns `None` when the bytes are not UTF-8 or do not parse, so a
    /// caller reading a numeric option does not have to check both.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// assert_eq!(TmuxText::from("2000").parse::<u32>(), Some(2000));
    /// assert_eq!(TmuxText::from("many").parse::<u32>(), None);
    /// ```
    #[must_use]
    pub fn parse<T: std::str::FromStr>(&self) -> Option<T> {
        self.as_str().ok()?.parse().ok()
    }

    /// Return `true` when these bytes begin with `prefix`.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes([b'o', b'k', 0xff]);
    /// assert!(text.starts_with("ok"));
    /// assert!(text.starts_with(b"ok\xff"));
    /// assert!(!text.starts_with("err"));
    /// ```
    #[must_use]
    pub fn starts_with(&self, prefix: impl AsRef<[u8]>) -> bool {
        self.bytes.starts_with(prefix.as_ref())
    }

    /// Return `true` when these bytes end with `suffix`.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes([0xff, b'4', b'2']);
    /// assert!(text.ends_with("42"));
    /// assert!(text.ends_with(b"\xff42"));
    /// assert!(!text.ends_with("43"));
    /// ```
    #[must_use]
    pub fn ends_with(&self, suffix: impl AsRef<[u8]>) -> bool {
        self.bytes.ends_with(suffix.as_ref())
    }

    /// Return `true` when `needle` occurs anywhere inside these bytes.
    ///
    /// An empty `needle` matches every value, matching [`str::contains`].
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes([b'a', 0xff, b'o', b'k', b'z']);
    /// assert!(text.contains("ok"));
    /// assert!(text.contains(b"\xffok"));
    /// assert!(text.contains(""));
    /// assert!(!text.contains("no"));
    /// ```
    #[must_use]
    pub fn contains(&self, needle: impl AsRef<[u8]>) -> bool {
        let needle = needle.as_ref();
        needle.is_empty()
            || self
                .bytes
                .windows(needle.len())
                .any(|window| window == needle)
    }

    /// Return the bytes after `prefix` when present.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from("session:1");
    /// assert_eq!(text.strip_prefix("session:"), Some(b"1".as_slice()));
    /// assert_eq!(text.strip_prefix("window:"), None);
    /// ```
    #[must_use]
    pub fn strip_prefix(&self, prefix: impl AsRef<[u8]>) -> Option<&[u8]> {
        self.bytes.strip_prefix(prefix.as_ref())
    }

    /// Return the bytes before `suffix` when present.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from("ready\n");
    /// assert_eq!(text.strip_suffix("\n"), Some(b"ready".as_slice()));
    /// assert_eq!(text.strip_suffix("\r\n"), None);
    /// ```
    #[must_use]
    pub fn strip_suffix(&self, suffix: impl AsRef<[u8]>) -> Option<&[u8]> {
        self.bytes.strip_suffix(suffix.as_ref())
    }

    /// Return a slice with leading and trailing ASCII whitespace removed.
    ///
    /// Non-ASCII and invalid UTF-8 bytes are preserved verbatim.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// let text = TmuxText::from_bytes(b"  ok\xff \t\r\n");
    /// assert_eq!(text.trim_ascii(), b"ok\xff");
    /// ```
    #[must_use]
    pub fn trim_ascii(&self) -> &[u8] {
        self.bytes.trim_ascii()
    }

    /// Return a slice with leading ASCII whitespace removed.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// assert_eq!(TmuxText::from(" \tready ").trim_ascii_start(), b"ready ");
    /// ```
    #[must_use]
    pub fn trim_ascii_start(&self) -> &[u8] {
        self.bytes.trim_ascii_start()
    }

    /// Return a slice with trailing ASCII whitespace removed.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxText;
    ///
    /// assert_eq!(TmuxText::from(" ready\r\n").trim_ascii_end(), b" ready");
    /// ```
    #[must_use]
    pub fn trim_ascii_end(&self) -> &[u8] {
        self.bytes.trim_ascii_end()
    }
}

fn take_prefix_chars(text: &str, max_chars: usize) -> (usize, usize) {
    if max_chars == 0 {
        return (0, 0);
    }
    let mut taken = 0;
    for (index, _) in text.char_indices() {
        if taken == max_chars {
            return (index, taken);
        }
        taken += 1;
    }
    (text.len(), taken)
}

fn count_lossy_chars(bytes: &[u8]) -> usize {
    bytes
        .utf8_chunks()
        .map(|chunk| chunk.valid().chars().count() + usize::from(!chunk.invalid().is_empty()))
        .sum()
}

fn write_lossy_truncated(
    bytes: &[u8],
    formatter: &mut fmt::Formatter<'_>,
    max_chars: Option<usize>,
) -> fmt::Result {
    let mut remaining = max_chars.unwrap_or(usize::MAX);
    for chunk in bytes.utf8_chunks() {
        if remaining == 0 {
            break;
        }
        let valid = chunk.valid();
        let (end, taken) = take_prefix_chars(valid, remaining);
        if end > 0 {
            formatter.write_str(&valid[..end])?;
            remaining -= taken;
        }
        if !chunk.invalid().is_empty() && remaining > 0 {
            formatter.write_str("\u{FFFD}")?;
            remaining -= 1;
        }
    }
    Ok(())
}

fn write_pads(formatter: &mut fmt::Formatter<'_>, count: usize) -> fmt::Result {
    let fill = formatter.fill();
    for _ in 0..count {
        formatter.write_char(fill)?;
    }
    Ok(())
}

impl fmt::Display for DisplayLossy<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Ok(text) = std::str::from_utf8(self.bytes) {
            return formatter.pad(text);
        }
        let width = formatter.width();
        let precision = formatter.precision();
        if width.is_none() && precision.is_none() {
            return write_lossy_truncated(self.bytes, formatter, None);
        }
        let mut display_chars = count_lossy_chars(self.bytes);
        if let Some(limit) = precision {
            display_chars = display_chars.min(limit);
        }
        let padding = width.unwrap_or(0).saturating_sub(display_chars);
        match formatter.align().unwrap_or(fmt::Alignment::Left) {
            fmt::Alignment::Left => {
                write_lossy_truncated(self.bytes, formatter, precision)?;
                write_pads(formatter, padding)
            }
            fmt::Alignment::Right => {
                write_pads(formatter, padding)?;
                write_lossy_truncated(self.bytes, formatter, precision)
            }
            fmt::Alignment::Center => {
                let left = padding / 2;
                let right = padding - left;
                write_pads(formatter, left)?;
                write_lossy_truncated(self.bytes, formatter, precision)?;
                write_pads(formatter, right)
            }
        }
    }
}

impl fmt::Debug for DisplayLossy<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DisplayLossy(<redacted>)")
    }
}

fn fmt_unredacted(bytes: &[u8], formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_char('"')?;
    for chunk in bytes.utf8_chunks() {
        for ch in chunk.valid().chars() {
            match ch {
                '\0' => formatter.write_str("\\0")?,
                '\t' => formatter.write_str("\\t")?,
                '\r' => formatter.write_str("\\r")?,
                '\n' => formatter.write_str("\\n")?,
                '\\' => formatter.write_str("\\\\")?,
                '"' => formatter.write_str("\\\"")?,
                '\x01'..='\x1f' | '\x7f' => write!(formatter, "\\x{:02x}", ch as u8)?,
                _ if ch.is_control() => write!(formatter, "{}", ch.escape_debug())?,
                _ => formatter.write_char(ch)?,
            }
        }
        for &byte in chunk.invalid() {
            write!(formatter, "\\x{byte:02x}")?;
        }
    }
    formatter.write_char('"')
}

impl fmt::Display for DebugUnredacted<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_unredacted(self.bytes, formatter)
    }
}

impl fmt::Debug for DebugUnredacted<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_unredacted(self.bytes, formatter)
    }
}

impl From<&str> for TmuxText {
    fn from(value: &str) -> Self {
        Self::from_bytes(value.as_bytes())
    }
}

impl AsRef<[u8]> for TmuxText {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl From<String> for TmuxText {
    fn from(value: String) -> Self {
        Self::from_bytes(value.into_bytes())
    }
}

/// Compare tmux bytes against a string without converting either.
///
/// tmux text is bytes, but the thing it is usually compared against is a
/// literal. Requiring `.as_bytes()` at every comparison put the burden on the
/// common case to serve the rare one.
///
/// Text that is not valid UTF-8 never equals a `str`, which is the honest
/// answer: a `str` cannot hold those bytes, so nothing it contains can match.
///
/// # Examples
///
/// ```
/// use libtmux_core::TmuxText;
///
/// assert_eq!(TmuxText::from("editor"), *"editor");
/// assert!(TmuxText::from("editor") == "editor");
/// assert!(TmuxText::from(vec![0xff]) != "\u{fffd}");
/// ```
impl PartialEq<str> for TmuxText {
    fn eq(&self, other: &str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl PartialEq<&str> for TmuxText {
    fn eq(&self, other: &&str) -> bool {
        self == *other
    }
}

impl PartialEq<String> for TmuxText {
    fn eq(&self, other: &String) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl PartialEq<Cow<'_, str>> for TmuxText {
    fn eq(&self, other: &Cow<'_, str>) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

/// Compare tmux bytes against bytes, for a name that is not a literal.
impl PartialEq<[u8]> for TmuxText {
    fn eq(&self, other: &[u8]) -> bool {
        self.as_bytes() == other
    }
}

impl PartialEq<&[u8]> for TmuxText {
    fn eq(&self, other: &&[u8]) -> bool {
        self == *other
    }
}

impl PartialEq<Vec<u8>> for TmuxText {
    fn eq(&self, other: &Vec<u8>) -> bool {
        self.as_bytes() == other.as_slice()
    }
}

impl PartialEq<Cow<'_, [u8]>> for TmuxText {
    fn eq(&self, other: &Cow<'_, [u8]>) -> bool {
        self.as_bytes() == other.as_ref()
    }
}

impl<const N: usize> PartialEq<[u8; N]> for TmuxText {
    fn eq(&self, other: &[u8; N]) -> bool {
        self.as_bytes() == other.as_slice()
    }
}

impl<const N: usize> PartialEq<&[u8; N]> for TmuxText {
    fn eq(&self, other: &&[u8; N]) -> bool {
        self.as_bytes() == other.as_slice()
    }
}

impl<const N: usize> PartialEq<TmuxText> for [u8; N] {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl<const N: usize> PartialEq<TmuxText> for &[u8; N] {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl PartialEq<TmuxText> for [u8] {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl PartialEq<TmuxText> for &[u8] {
    fn eq(&self, other: &TmuxText) -> bool {
        other == *self
    }
}

impl PartialEq<TmuxText> for Vec<u8> {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl PartialEq<TmuxText> for Cow<'_, [u8]> {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl PartialEq<TmuxText> for str {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl PartialEq<TmuxText> for &str {
    fn eq(&self, other: &TmuxText) -> bool {
        other == *self
    }
}

impl PartialEq<TmuxText> for String {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl PartialEq<TmuxText> for Cow<'_, str> {
    fn eq(&self, other: &TmuxText) -> bool {
        other == self
    }
}

impl Borrow<[u8]> for TmuxText {
    fn borrow(&self) -> &[u8] {
        &self.bytes
    }
}

impl From<Vec<u8>> for TmuxText {
    fn from(value: Vec<u8>) -> Self {
        Self::from_bytes(value)
    }
}

impl From<&[u8]> for TmuxText {
    fn from(value: &[u8]) -> Self {
        Self::from_bytes(value)
    }
}

impl<const N: usize> From<[u8; N]> for TmuxText {
    fn from(value: [u8; N]) -> Self {
        Self::from_bytes(value)
    }
}

impl<const N: usize> From<&[u8; N]> for TmuxText {
    fn from(value: &[u8; N]) -> Self {
        Self::from_bytes(value.as_slice())
    }
}

impl From<Box<[u8]>> for TmuxText {
    fn from(value: Box<[u8]>) -> Self {
        Self::from_bytes(value)
    }
}

impl From<Cow<'_, [u8]>> for TmuxText {
    fn from(value: Cow<'_, [u8]>) -> Self {
        Self::from_bytes(value.into_owned())
    }
}

impl From<Cow<'_, str>> for TmuxText {
    fn from(value: Cow<'_, str>) -> Self {
        Self::from_bytes(value.into_owned())
    }
}

impl fmt::Debug for TmuxText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TmuxText(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_borrow_and_from_conversions_preserve_bytes() {
        let mut map = std::collections::HashMap::new();
        map.insert(TmuxText::from(b"alpha"), 1_u32);
        map.insert(TmuxText::from(*b"beta\xff"), 2_u32);
        assert_eq!(map.get(b"alpha".as_slice()), Some(&1));
        assert_eq!(map.get(b"beta\xff".as_slice()), Some(&2));
        assert_eq!(TmuxText::default().as_bytes(), b"");
        assert_eq!(TmuxText::from(&b"slice"[..]).as_bytes(), b"slice");
        assert_eq!(
            TmuxText::from(Box::<[u8]>::from(*b"box")).as_bytes(),
            b"box"
        );
        assert_eq!(
            TmuxText::from(Cow::Borrowed(b"cb".as_slice())).as_bytes(),
            b"cb"
        );
        assert_eq!(TmuxText::from(Cow::Borrowed("cs")).as_bytes(), b"cs");
    }

    #[test]
    fn display_lossy_matches_to_string_lossy_across_alignments_and_precision() {
        let valid = TmuxText::from("alpha");
        let invalid = TmuxText::from_bytes([b'a', 0xff, b'b', 0x80, 0x81, b'c']);
        let empty = TmuxText::from_bytes([]);

        for text in [&valid, &invalid, &empty] {
            let owned = text.to_string_lossy().into_owned();
            let lossy = text.display_lossy();
            assert_eq!(format!("{lossy}"), owned);
            assert_eq!(format!("{lossy:8}"), format!("{owned:8}"));
            assert_eq!(format!("{lossy:<8}"), format!("{owned:<8}"));
            assert_eq!(format!("{lossy:>8}"), format!("{owned:>8}"));
            assert_eq!(format!("{lossy:^8}"), format!("{owned:^8}"));
            assert_eq!(format!("{lossy:*>7}"), format!("{owned:*>7}"));
            assert_eq!(format!("{lossy:.^7}"), format!("{owned:.^7}"));
            assert_eq!(format!("{lossy:.0}"), format!("{owned:.0}"));
            assert_eq!(format!("{lossy:.3}"), format!("{owned:.3}"));
            assert_eq!(format!("{lossy:*>6.3}"), format!("{owned:*>6.3}"));
            assert_eq!(format!("{lossy:?}"), "DisplayLossy(<redacted>)");
            assert_eq!(format!("{text:?}"), "TmuxText(<redacted>)");
        }
    }

    #[test]
    fn debug_unredacted_escapes_controls_and_distinguishes_invalid_utf8_from_replacement() {
        let text = TmuxText::from_bytes(
            [
                b"ok \"quoted\" \\ \0\t\r\n\x01\x1b\x7f".as_slice(),
                "\u{9b}\u{fffd}\u{2603}".as_bytes(),
                &[0xff, 0x80],
            ]
            .concat(),
        );
        let expected = "\"ok \\\"quoted\\\" \\\\ \\0\\t\\r\\n\\x01\\x1b\\x7f\\u{9b}\u{fffd}\u{2603}\\xff\\x80\"";
        assert_eq!(format!("{}", text.debug_unredacted()), expected);
        assert_eq!(format!("{:?}", text.debug_unredacted()), expected);
        assert_eq!(format!("{text:?}"), "TmuxText(<redacted>)");
    }

    #[test]
    fn len_is_empty_and_symmetric_partial_eq_match_exact_bytes() {
        let empty = TmuxText::from("");
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);

        let raw = TmuxText::from_bytes([b'a', 0xff, b'b']);
        assert!(!raw.is_empty());
        assert_eq!(raw.len(), 3);

        let text = TmuxText::from("session");
        let owned_str = String::from("session");
        let cow_str: Cow<'_, str> = Cow::Borrowed("session");
        let vec_bytes = b"session".to_vec();
        let slice_bytes: &[u8] = b"session";
        let cow_bytes: Cow<'_, [u8]> = Cow::Owned(b"session".to_vec());

        assert_eq!(text, owned_str);
        assert_eq!(owned_str, text);
        assert_eq!(text, cow_str);
        assert_eq!(cow_str, text);
        assert_eq!(text, vec_bytes);
        assert_eq!(vec_bytes, text);
        assert_eq!(text, slice_bytes);
        assert_eq!(slice_bytes, text);
        assert_eq!(text, cow_bytes);
        assert_eq!(cow_bytes, text);

        assert_ne!(raw, String::from("a\u{fffd}b"));
        assert_ne!(String::from("a\u{fffd}b"), raw);
        assert_ne!(raw, Cow::Borrowed("a\u{fffd}b"));
        assert_ne!(Cow::Borrowed("a\u{fffd}b"), raw);
    }

    #[test]
    fn byte_safe_helpers_and_array_partial_eq_handle_invalid_utf8_and_nul() {
        let text = TmuxText::from_bytes(b" \tpre\0\xffmid\xfe\r\n");
        let exact = TmuxText::from("42");

        assert_eq!(exact, b"42");
        assert_eq!(b"42", exact);
        assert_eq!(exact, *b"42");
        assert_eq!(*b"42", exact);
        assert_ne!(exact, b"43");

        assert!(text.starts_with(b" \tpre\0"));
        assert!(text.ends_with(b"\xfe\r\n"));
        assert!(text.contains(b"\0\xffmid"));
        assert!(text.contains("mid"));
        assert!(text.contains(""));
        assert!(text.contains(b""));
        assert!(text.contains(TmuxText::from("mid")));
        assert!(!text.contains(b"missing"));
        assert!(!TmuxText::from("a").contains("longer"));

        assert_eq!(
            text.strip_prefix(" \t"),
            Some(b"pre\0\xffmid\xfe\r\n".as_slice())
        );
        assert_eq!(text.strip_prefix("no"), None);
        assert_eq!(
            text.strip_suffix("\r\n"),
            Some(b" \tpre\0\xffmid\xfe".as_slice())
        );
        assert_eq!(text.strip_suffix("no"), None);

        assert_eq!(text.trim_ascii(), b"pre\0\xffmid\xfe");
        assert_eq!(text.trim_ascii_start(), b"pre\0\xffmid\xfe\r\n");
        assert_eq!(text.trim_ascii_end(), b" \tpre\0\xffmid\xfe");

        assert_eq!(format!("{text:?}"), "TmuxText(<redacted>)");
    }
}
