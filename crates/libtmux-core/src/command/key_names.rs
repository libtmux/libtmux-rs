//! The tmux key syntax used by named pane input.

/*
 * Key names and grammar adapted from tmux key-string.c and tmux.h.
 * Copyright (c) 2007 Nicholas Marriott <nicholas.marriott@gmail.com>
 *
 * Permission to use, copy, modify, and distribute this software for any
 * purpose with or without fee is hereby granted, provided that the above
 * copyright notice and this permission notice appear in all copies.
 *
 * THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
 * WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
 * MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
 * ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
 * WHATSOEVER RESULTING FROM LOSS OF MIND, USE, DATA OR PROFITS, WHETHER
 * IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING
 * OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
 */

use crate::{ReleaseSuffix, ReleaseVersion, TmuxVersion};

const BASE: ReleaseVersion = TmuxVersion::MIN_SUPPORTED;
const TMUX_3_5: ReleaseVersion = ReleaseVersion::new(3, 5, ReleaseSuffix::FINAL);
const TMUX_3_6: ReleaseVersion = ReleaseVersion::new(3, 6, ReleaseSuffix::FINAL);
const TMUX_3_7: ReleaseVersion = ReleaseVersion::new(3, 7, ReleaseSuffix::FINAL);
const TMUX_3_8: ReleaseVersion = ReleaseVersion::new(3, 8, ReleaseSuffix::FINAL);

pub(super) fn required_release(key: &str) -> Option<ReleaseVersion> {
    if let Some(hex) = key.strip_prefix("0x") {
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return char::from_u32(u32::from_str_radix(hex, 16).ok()?).map(|_| BASE);
    }

    let mut key = key;
    let mut control = false;
    if let Some(base) = key.strip_prefix('^').filter(|base| !base.is_empty()) {
        control = true;
        key = base;
    }
    while let [modifier, b'-', ..] = key.as_bytes() {
        match modifier.to_ascii_lowercase() {
            b'c' => control = true,
            b'm' | b's' => {}
            _ => return None,
        }
        key = &key[2..];
    }

    if let Ok(character) = key.parse::<char>() {
        if character < ' ' {
            return None;
        }
        // Through 3.4 the parser rejects Ctrl with these ASCII punctuation
        // keys instead of passing the modified code to the terminal encoder.
        let old_control = u8::try_from(character)
            .is_ok_and(|byte| b" !#()+,-.0123456789:;<=>'?\x7f`/".contains(&byte))
            || matches!(character, '@'..='_' | 'a'..='z');
        let needs = if control && character.is_ascii() && !old_control {
            TMUX_3_5
        } else {
            BASE
        };
        return Some(needs);
    }

    // User key numbers form a whole operand. Older sscanf accepts trailing
    // characters as part of this spelling, and current tmux rejects them.
    if let Some(number) = key
        .strip_prefix("User")
        .filter(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return match number.parse::<u16>().ok()? {
            0..=999 => Some(BASE),
            1000 => Some(TMUX_3_7),
            _ => None,
        };
    }

    let key = key.to_ascii_lowercase();
    match key.as_str() {
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12"
        | "ic" | "insert" | "dc" | "delete" | "home" | "end" | "npage" | "pagedown" | "pgdn"
        | "ppage" | "pageup" | "pgup" | "tab" | "btab" | "space" | "bspace" | "enter"
        | "escape" | "up" | "down" | "left" | "right" | "kp/" | "kp*" | "kp-" | "kp7" | "kp8"
        | "kp9" | "kp+" | "kp4" | "kp5" | "kp6" | "kp1" | "kp2" | "kp3" | "kpenter" | "kp0"
        | "kp." => Some(BASE),
        "[nul]" | "[soh]" | "[stx]" | "[etx]" | "[eot]" | "[enq]" | "[asc]" | "[bel]" | "[bs]"
        | "[lf]" | "[vt]" | "[ff]" | "[so]" | "[si]" | "[dle]" | "[dc1]" | "[dc2]" | "[dc3]"
        | "[dc4]" | "[nak]" | "[syn]" | "[etb]" | "[can]" | "[em]" | "[sub]" | "[fs]" | "[gs]"
        | "[rs]" | "[us]" => Some(TMUX_3_5),
        spelling => mouse_release(spelling),
    }
}

fn mouse_release(key: &str) -> Option<ReleaseVersion> {
    let location = key
        .strip_prefix("wheelup")
        .or_else(|| key.strip_prefix("wheeldown"))
        .or_else(|| {
            [
                "mousedown",
                "mouseup",
                "mousedragend",
                "mousedrag",
                "secondclick",
                "doubleclick",
                "tripleclick",
            ]
            .iter()
            .find_map(|prefix| {
                let suffix = key.strip_prefix(prefix)?;
                let end = suffix.bytes().take_while(u8::is_ascii_digit).count();
                match &suffix[..end] {
                    "1" | "2" | "3" | "6" | "7" | "8" | "9" | "10" | "11" => Some(&suffix[end..]),
                    _ => None,
                }
            })
        })?;

    match location {
        "pane" | "status" | "statusleft" | "statusright" | "statusdefault" | "border" => Some(BASE),
        "scrollbarup" | "scrollbarslider" | "scrollbardown" => Some(TMUX_3_6),
        "control0" | "control1" | "control2" | "control3" | "control4" | "control5"
        | "control6" | "control7" | "control8" | "control9" => Some(TMUX_3_7),
        "empty" => Some(TMUX_3_8),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_input_matches_supported_release_boundaries() {
        for (expected, keys) in [
            (
                Some(BASE),
                &[
                    "eNTeR",
                    "m-S-Up",
                    "λ",
                    "0x3bb",
                    "C-?",
                    "^",
                    "^b",
                    "MouseDragEnd11Border",
                    "User999",
                ][..],
            ),
            (Some(TMUX_3_5), &["M-C-~", "^%", "[STX]", "C-[CAN]"][..]),
            (Some(TMUX_3_6), &["WheelUpScrollbarUp"][..]),
            (Some(TMUX_3_7), &["MouseDown1Control9", "User1000"][..]),
            (Some(TMUX_3_8), &["MouseUp7Empty"][..]),
            (
                None,
                &[
                    "",
                    "bad",
                    "C-None",
                    "Any",
                    "Enterx",
                    "Q-Up",
                    "C-",
                    "0xd800",
                    "0x41typo",
                    "User3typo",
                    "MouseDown11",
                    "MouseDown4Pane",
                ][..],
            ),
        ] {
            for key in keys {
                assert_eq!(required_release(key), expected, "{key}");
            }
        }
    }
}
