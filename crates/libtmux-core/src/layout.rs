//! tmux layout presets and validation.

use crate::TmuxVersion;
use crate::driver::Error;
use std::{ffi::OsStr, fmt};

/// One of the pane arrangements tmux knows by name.
///
/// tmux has exactly these, so a layout that does not exist is a compile error
/// rather than a refusal at the far end of a round trip. A saved layout
/// string is a different thing and goes through a saved layout value.
///
/// # Examples
///
/// ```
/// use libtmux_core::layout::Layout;
/// assert_eq!(Layout::EvenHorizontal.as_str(), "even-horizontal");
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum Layout {
    /// Panes side by side, each the full height.
    EvenHorizontal,
    /// Panes stacked, each the full width.
    EvenVertical,
    /// One large pane above a row of the rest.
    MainHorizontal,
    /// The arrangement of [`Layout::MainHorizontal`] with the large pane
    /// below the row rather than above it.
    MainHorizontalMirrored,
    /// One large pane beside a column of the rest.
    MainVertical,
    /// The arrangement of [`Layout::MainVertical`] with the large pane on
    /// the right rather than the left.
    MainVerticalMirrored,
    /// Panes in as even a grid as their count allows.
    Tiled,
}

impl Layout {
    /// The name tmux knows this layout by.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EvenHorizontal => "even-horizontal",
            Self::EvenVertical => "even-vertical",
            Self::MainHorizontal => "main-horizontal",
            Self::MainHorizontalMirrored => "main-horizontal-mirrored",
            Self::MainVertical => "main-vertical",
            Self::MainVerticalMirrored => "main-vertical-mirrored",
            Self::Tiled => "tiled",
        }
    }

    /// Whether this release's tree carries the preset.
    ///
    /// `has_behavior`, not `meets`: a development identifier carries what its
    /// release number implies, and clamping one to the crate's floor hides a
    /// preset the running tmux has.
    #[doc(hidden)]
    #[must_use]
    pub fn is_in(self, version: &TmuxVersion) -> bool {
        version.has_behavior(&self.minimum_release())
    }

    /// The first tmux release that arranges panes this way.
    ///
    /// The mirrored pair arrived in 3.5; the rest predate everything this
    /// crate supports.
    #[must_use]
    pub const fn minimum_release(self) -> crate::ReleaseVersion {
        match self {
            Self::MainHorizontalMirrored | Self::MainVerticalMirrored => {
                crate::version::since::MIRRORED_LAYOUTS
            }
            _ => TmuxVersion::MIN_SUPPORTED,
        }
    }
}

impl fmt::Display for Layout {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

const NAMES: [Layout; 7] = [
    Layout::EvenHorizontal,
    Layout::EvenVertical,
    Layout::MainHorizontal,
    Layout::MainVertical,
    Layout::Tiled,
    Layout::MainHorizontalMirrored,
    Layout::MainVerticalMirrored,
];

fn named(input: &[u8], mirrored: bool) -> Option<Layout> {
    let names = &NAMES[..if mirrored { 7 } else { 5 }];
    if let Some(layout) = names
        .iter()
        .find(|layout| layout.as_str().as_bytes() == input)
    {
        return Some(*layout);
    }
    let mut matches = names
        .iter()
        .filter(|layout| layout.as_str().as_bytes().starts_with(input));
    let first = matches.next().copied()?;
    matches.next().is_none().then_some(first)
}

#[doc(hidden)]
#[must_use]
pub fn accepts(input: &[u8], panes: usize, mirrored: bool) -> bool {
    if input.is_empty() || panes == 0 {
        return false;
    }
    if named(input, mirrored).is_some() {
        return true;
    }
    if input.len() <= 5 || input[4] != b',' || !input[..4].iter().all(u8::is_ascii_hexdigit) {
        return false;
    }
    let expected = std::str::from_utf8(&input[..4])
        .ok()
        .and_then(|header| u16::from_str_radix(header, 16).ok());
    let body = &input[5..];
    let checksum = body.iter().fold(0_u16, |sum, byte| {
        sum.rotate_right(1).wrapping_add(u16::from(*byte))
    });
    if expected != Some(checksum) {
        return false;
    }
    let mut parser = Parser {
        input: body,
        offset: 0,
        leaves: 0,
    };
    parser.cell(0) && parser.offset == body.len() && parser.leaves >= panes
}

#[doc(hidden)]
pub fn prepare<'a>(
    layouts: impl IntoIterator<Item = (&'a OsStr, usize)>,
) -> Result<Vec<(&'a OsStr, usize)>, Error> {
    let mut pending = Vec::new();
    for (layout, panes) in layouts {
        let bytes = layout.as_encoded_bytes();
        if bytes.starts_with(b"{") {
            pending.push((layout, panes));
            continue;
        }
        let before = accepts(bytes, panes, false);
        let after = accepts(bytes, panes, true);
        if !before && !after {
            return Err(Error::from_invalid_layout(
                "use a unique layout name or a checksummed nonempty tree with enough pane cells",
            ));
        }
        if before != after {
            pending.push((layout, panes));
        }
    }
    Ok(pending)
}

#[doc(hidden)]
pub fn resolve(pending: &[(&OsStr, usize)], version: &TmuxVersion) -> Result<(), Error> {
    let mirrored = version
        .behavior_release()
        .is_none_or(|release| release >= crate::since::MIRRORED_LAYOUTS);
    for (layout, panes) in pending {
        let bytes = layout.as_encoded_bytes();
        if bytes.starts_with(b"{") {
            version.require("a JSON layout string", crate::since::JSON_LAYOUTS)?;
            continue;
        }
        if !accepts(bytes, *panes, mirrored) {
            if let Some(layout) = named(bytes, true) {
                version.require(layout.as_str(), layout.minimum_release())?;
            }
            return Err(Error::from_invalid_layout(
                "use a layout name that is unique on the running tmux version",
            ));
        }
    }
    Ok(())
}

struct Parser<'a> {
    input: &'a [u8],
    offset: usize,
    leaves: usize,
}

impl Parser<'_> {
    fn take(&mut self, byte: u8) -> bool {
        if self.input.get(self.offset) != Some(&byte) {
            return false;
        }
        self.offset += 1;
        true
    }

    fn number(&mut self) -> bool {
        let start = self.offset;
        let mut value = 0_u32;
        while let Some(digit) = self.input.get(self.offset) {
            if !digit.is_ascii_digit() {
                break;
            }
            let Some(next) = value
                .checked_mul(10)
                .and_then(|value| value.checked_add(u32::from(digit - b'0')))
            else {
                return false;
            };
            value = next;
            self.offset += 1;
        }
        self.offset > start
    }

    fn cell(&mut self, depth: usize) -> bool {
        if depth > 256
            || !self.number()
            || !self.take(b'x')
            || !self.number()
            || !self.take(b',')
            || !self.number()
            || !self.take(b',')
            || !self.number()
        {
            return false;
        }
        let saved = self.offset;
        if self.take(b',') && (!self.number() || self.input.get(self.offset) == Some(&b'x')) {
            self.offset = saved;
        }
        let close = if self.take(b'{') {
            b'}'
        } else if self.take(b'[') {
            b']'
        } else {
            self.leaves += 1;
            return true;
        };
        if !self.cell(depth + 1) {
            return false;
        }
        while self.take(b',') {
            if !self.cell(depth + 1) {
                return false;
            }
        }
        self.take(close)
    }
}

/// Exercise layout validation for fuzzing; not a supported API.
#[cfg(feature = "unstable-fuzzing")]
#[doc(hidden)]
pub fn __fuzz_layout(input: &[u8]) {
    let _ = accepts(input, 1, false);
    let _ = accepts(input, 2, true);
}
