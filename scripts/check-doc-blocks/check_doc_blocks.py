#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Fail when a doc comment has been split across two items.

A doc comment is an attribute, so neither rustdoc nor the compiler checks that
the prose describes the item it precedes. A block inserted one line too high
lands inside the previous item's comment, and what renders is one type wearing
another's summary.

A split lands mid-sentence, so the item inheriting the remainder opens with a
fragment. That is why a summary must begin like a sentence.

A split falling on a sentence boundary reads as prose either way. It leaves a
structural mark instead: the displaced block lands below an attribute of the
item above, so a `///` follows a non-doc `#[...]`. Rust accepts that order and
rustdoc renders it.

A split falling on a sentence boundary *above* the attributes leaves neither
mark: every line still reads as prose and the block still sits where a doc
block belongs. What it leaves is a first paragraph holding two sentences, which
rustdoc renders as one run-on summary. WRITING.md requires the opposite -- "the
first sentence stands alone" -- so a second sentence on the line after the
summary is the mark. Both real splits this rule found were a block inserted one
line too low, which left the item below wearing its neighbour's summary and the
item further down with none.

    check_doc_blocks.py [FILE_OR_DIRECTORY ...]    # default: crates
"""

from __future__ import annotations

import pathlib
import re
import sys

# Lowercase because that is how each spells its own name.
PROPER_NOUNS = ("tmux", "libtmux", "rustc", "cargo", "macOS", "iTerm")

RUST_NON_CODE = re.compile(
    r'\b(?:b|c)?r(?P<hashes>\#*)"[\s\S]*?"(?P=hashes)'
    r'|"(?:\\[\s\S]|[^"\\])*"'
    r"|'(?:\\.|[^'\\])'"
    r"|//[^\n]*|/\*[\s\S]*?\*/"
)


def attribute_ends(lines: list[str]) -> dict[int, bool]:
    """Map each attribute's final line to whether it contributes documentation."""
    found = {}
    index = 0
    while index < len(lines):
        if not lines[index].strip().startswith(("#[", "#![")):
            index += 1
            continue
        text = ""
        while index < len(lines):
            text += lines[index] + "\n"
            code = RUST_NON_CODE.sub(" ", text)
            if code.count("[") == code.count("]"):
                found[index] = re.search(r"\bdoc\s*=", code) is not None
                break
            index += 1
        index += 1
    return found


def starts_doc_block(lines: list[str], index: int, attributes: dict[int, bool]) -> bool:
    """A comment after documentation attributes continues their existing block."""
    previous = lines[index - 1].strip() if index else ""
    return not previous.startswith(("///", "//!")) and not attributes.get(index - 1, False)


def summary_lines(
    lines: list[str], attributes: dict[int, bool] | None = None
) -> list[tuple[int, str]]:
    """Yield `(line number, text)` for the first line of each doc block."""
    attributes = attribute_ends(lines) if attributes is None else attributes
    found = []
    for index, line in enumerate(lines):
        stripped = line.strip()
        if not (stripped.startswith(("///", "//!"))):
            continue

        # Only the first line of a block.
        if not starts_doc_block(lines, index, attributes):
            continue

        body = stripped[3:].strip()
        if body:
            found.append((index + 1, body))
    return found


def blocks_below_an_attribute(
    lines: list[str], attributes: dict[int, bool] | None = None
) -> list[tuple[int, str]]:
    """Yield `(line number, text)` for each doc block sitting under an attribute.

    A doc comment belongs above its item's attributes, not between them.

    An attribute carrying documentation is exempt: `cfg_attr(..., doc = "...")`
    is how a gated example is written, and prose either side of it is meant.
    """
    attributes = attribute_ends(lines) if attributes is None else attributes
    found = []
    for index, line in enumerate(lines):
        stripped = line.strip()
        if not stripped.startswith("///"):
            continue
        # Only the first line of a block; the rest inherit its position.
        if not starts_doc_block(lines, index, attributes):
            continue
        if index - 1 not in attributes:
            continue
        found.append((index + 1, stripped[3:].strip() or "<blank>"))
    return found


# A period that ends an abbreviation or a version rather than a sentence.
NOT_A_SENTENCE_END = re.compile(
    r"(?:\b[a-z]\.[a-z]\.|\betc\.|\bvs\.|\bcf\.|\bal\.|\bNo\.|\d\.\d\w*\.)$",
    re.IGNORECASE,
)


def run_on_summaries(
    lines: list[str], attributes: dict[int, bool] | None = None
) -> list[tuple[int, str, str]]:
    """Yield `(line number, summary, intruder)` for a two-sentence summary.

    rustdoc's summary is the first paragraph, so a sentence on the line
    directly after it joins it. A continuation line is not a second sentence:
    only a capitalised word starts one, and a blank `///` ends the paragraph
    before it can.
    """
    attributes = attribute_ends(lines) if attributes is None else attributes
    found = []
    for index, line in enumerate(lines):
        stripped = line.strip()
        if not stripped.startswith("///"):
            continue
        if not starts_doc_block(lines, index, attributes):
            continue

        body = stripped[3:].strip()
        if not body.endswith(".") or NOT_A_SENTENCE_END.search(body):
            continue

        following = lines[index + 1].strip() if index + 1 < len(lines) else ""
        if not following.startswith("///"):
            continue
        intruder = following[3:].strip()
        # A blank `///` closes the paragraph, and a lowercase or symbol start
        # continues the sentence rather than opening one.
        if not intruder or not intruder[0].isupper():
            continue
        found.append((index + 1, body, intruder))
    return found


def offenders(path: pathlib.Path) -> list[str]:
    reported = []
    lines = path.read_text().splitlines()
    attributes = attribute_ends(lines)

    for number, body in summary_lines(lines, attributes):
        if body.startswith(PROPER_NOUNS):
            continue
        # A sentence, a code span, or a quantity all read as a summary.
        if body[0].isupper() or body[0].isdigit() or body[0] == "`":
            continue
        reported.append(f"{path}:{number}: doc opens mid-sentence: {body[:72]}")

    for number, body in blocks_below_an_attribute(lines, attributes):
        reported.append(f"{path}:{number}: doc sits below an attribute: {body[:72]}")

    for number, body, intruder in run_on_summaries(lines, attributes):
        reported.append(
            f"{path}:{number}: two sentences in one summary: {body[:48]!r} then {intruder[:48]!r}"
        )

    return reported


def main(roots: list[str]) -> int:
    found = []
    for root in roots:
        base = pathlib.Path(root)
        paths = [base] if base.is_file() else sorted(base.rglob("*.rs"))
        for path in paths:
            found.extend(offenders(path))

    if not found:
        print("doc blocks intact")
        return 0

    for line in found:
        print(line, file=sys.stderr)
    print(
        f"\n{len(found)} doc comment(s) are misplaced. A doc block was probably "
        "split across two items, leaving one wearing the tail of its "
        "neighbour's prose or sitting below an attribute it does not belong to.",
        file=sys.stderr,
    )
    return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:] or ["crates"]))
