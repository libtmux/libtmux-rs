//! Decode tmux's named option rows. Both clients receive these bytes from
//! `show-options`; transport selection and command execution stay with the client.

use crate::TmuxText;
use crate::formats::starts_variable;

use super::{OptionKind, option_schema};

/// Whether tmux stores and quotes this option as text.
#[must_use]
pub fn is_text_option(name: &str) -> bool {
    name.starts_with('@')
        || option_schema(name).is_some_and(|schema| schema.kind() == OptionKind::Text)
}

/// Decode a complete named text option reply, including unindexed arrays.
///
/// # Errors
///
/// Identifies the first malformed row by its zero-based index.
pub fn listed_text(stdout: &[u8], name: &str) -> Result<Option<TmuxText>, usize> {
    if stdout.is_empty() {
        return Ok(None);
    }
    let rows = stdout.strip_suffix(b"\n").ok_or(0_usize)?;
    let decode_row = |row| {
        listed_option(row, name)
            .filter(|(_, _, value)| !value.contains(&b'\n'))
            .and_then(|(_, _, value)| decode_option_string(value))
    };
    if name.starts_with('@') {
        return decode_row(rows).map(Some).ok_or(0);
    }
    // Some tmux releases print only the label for an empty array.
    if !rows.contains(&b' ') && !rows.contains(&b'\n') {
        return Ok(None);
    }
    let mut text = Vec::new();
    for (index, row) in rows.split(|byte| *byte == b'\n').enumerate() {
        let value = decode_row(row).ok_or(index)?;
        if index > 0 {
            text.push(b'\n');
        }
        text.extend_from_slice(value.as_bytes());
    }
    Ok(Some(TmuxText::from(text)))
}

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
        let after_label = |label: &str| {
            row.strip_prefix(label.as_bytes())
                .or_else(|| row.strip_prefix(&*visible_name(label, false)))
                .or_else(|| row.strip_prefix(&*visible_name(label, true)))
        };
        let remainder = after_label(requested).or_else(|| {
            // Older daemons print a decimal index even for selectors such as [-0].
            let (name, selector) = requested.strip_suffix(']')?.split_once('[')?;
            let slot = after_label(name)?.strip_prefix(b"[")?;
            let end = slot.iter().position(|&byte| byte == b']')?;
            let index = std::str::from_utf8(&slot[..end])
                .ok()?
                .parse::<u32>()
                .ok()?;
            if selector
                .parse::<u32>()
                .is_ok_and(|expected| index != expected)
            {
                return None;
            }
            Some(&slot[end + 1..])
        })?;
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
