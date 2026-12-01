//! Decode tmux's named option rows. Both clients receive these bytes from
//! `show-options`; transport selection and command execution stay with the client.

use crate::TmuxText;

/// Split a `name[index]` slot into its parts.
#[must_use]
pub fn split_slot(slot: &str) -> Option<(&str, u32)> {
    let (name, rest) = slot.split_once('[')?;
    let index = rest.strip_suffix(']')?.parse().ok()?;
    Some((name, index))
}

/// Split one named listing into its option name, inherited marker and value bytes.
///
/// The requested name disambiguates user options containing whitespace or a star.
#[must_use]
pub fn listed_option<'a>(row: &'a [u8], requested: &'a str) -> Option<(&'a str, bool, &'a [u8])> {
    if requested.starts_with('@') {
        // A user name can contain whitespace or end in a star.
        let normalized = split_slot(requested).map(|(name, index)| format!("{name}[{index}]"));
        let label = normalized.as_deref().unwrap_or(requested);
        let remainder = row
            .strip_prefix(label.as_bytes())
            .or_else(|| row.strip_prefix(&*visible_name(label, false)))
            .or_else(|| row.strip_prefix(&*visible_name(label, true)))?;
        let (inherited, value) = if let Some(value) = remainder.strip_prefix(b"* ") {
            (true, value)
        } else {
            (false, remainder.strip_prefix(b" ")?)
        };
        return Some((requested, inherited, value));
    }
    let mut fields = row.splitn(2, |byte| *byte == b' ');
    let label = std::str::from_utf8(fields.next()?).ok()?;
    let value = fields.next()?;
    let plain = label.trim_end_matches('*');
    Some((plain, plain != label, value))
}

/// Render a UTF-8 user option name as 3.4 and 3.5 print it.
fn visible_name(name: &str, quote_dollars: bool) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(name.len());
    for (index, byte) in name.bytes().enumerate() {
        match byte {
            b'$' if quote_dollars && starts_variable(name.as_bytes().get(index + 1).copied()) => {
                encoded.extend_from_slice(b"\\$");
            }
            7 => encoded.extend_from_slice(b"\\a"),
            8 => encoded.extend_from_slice(b"\\b"),
            11 => encoded.extend_from_slice(b"\\v"),
            12 => encoded.extend_from_slice(b"\\f"),
            13 => encoded.extend_from_slice(b"\\r"),
            1..=6 | 14..=31 | 127 => encoded.extend_from_slice(&[
                b'\\',
                b'0' + (byte >> 6),
                b'0' + ((byte >> 3) & 7),
                b'0' + (byte & 7),
            ]),
            _ => encoded.push(byte),
        }
    }
    encoded
}

fn starts_variable(next: Option<u8>) -> bool {
    next.is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'{'))
}

/// Reverse tmux's `args_escape` spelling, including its C-style and octal escapes.
#[must_use]
pub fn decode_option_string(escaped: &[u8]) -> Option<TmuxText> {
    let escaped = match escaped.first().copied()? {
        quote @ (b'\'' | b'"') => escaped[1..].strip_suffix(&[quote])?,
        _ => escaped,
    };
    let mut decoded = Vec::with_capacity(escaped.len());
    let mut bytes = escaped.iter();
    while let Some(&byte) = bytes.next() {
        if byte != b'\\' {
            decoded.push(byte);
            continue;
        }
        let byte = match *bytes.next()? {
            // In 3.4 the output pass adds a second slash before a dollar
            // followed by a variable name.
            b'\\'
                if bytes.as_slice().first() == Some(&b'$')
                    && starts_variable(bytes.as_slice().get(1).copied()) =>
            {
                *bytes.next()?
            }
            byte @ (b'\\' | b'"' | b'\'' | b'#' | b'$' | b'%' | b';' | b'{' | b'}' | b'~') => byte,
            b'a' => 7,
            b'b' => 8,
            b't' => 9,
            b'n' => 10,
            b'v' => 11,
            b'f' => 12,
            b'r' => 13,
            first @ b'0'..=b'3' => {
                let middle = bytes.next()?.checked_sub(b'0').filter(|digit| *digit < 8)?;
                let last = bytes.next()?.checked_sub(b'0').filter(|digit| *digit < 8)?;
                (first - b'0') * 64 + middle * 8 + last
            }
            _ => return None,
        };
        if byte == 0 {
            return None;
        }
        decoded.push(byte);
    }
    Some(TmuxText::from(decoded))
}
