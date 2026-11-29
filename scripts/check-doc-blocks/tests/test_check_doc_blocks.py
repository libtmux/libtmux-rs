"""Each split a doc comment can suffer is reported, and clean source is not."""

from __future__ import annotations

from pathlib import Path

import check_doc_blocks
import pytest


def report(tmp_path: Path, source: str) -> list[str]:
    path = tmp_path / "lib.rs"
    path.write_text(source, encoding="utf-8")
    return check_doc_blocks.offenders(path)


def test_clean_source_passes(tmp_path: Path) -> None:
    source = (
        "/// Returns the name.\n"
        "///\n"
        "/// The second paragraph may say more. It may have two sentences.\n"
        "#[must_use]\n"
        "pub fn name() {}\n"
        "\n"
        "/// `tmux` is a proper noun and a code span opens a summary.\n"
        "pub fn other() {}\n"
    )
    assert report(tmp_path, source) == []


@pytest.mark.parametrize(
    ("source", "message"),
    [
        ("/// and then the rest of a sentence.\npub fn a() {}\n", "opens mid-sentence"),
        ("#[must_use]\n/// Returns it.\npub fn a() {}\n", "sits below an attribute"),
        (
            "/// Returns the value.\n/// Also does more.\npub fn a() {}\n",
            "two sentences in one summary",
        ),
    ],
)
def test_each_kind_of_split_is_reported(tmp_path: Path, source: str, message: str) -> None:
    (problem,) = report(tmp_path, source)
    assert message in problem


def test_main_fails_on_a_split_and_passes_without_one(tmp_path: Path) -> None:
    clean = tmp_path / "clean.rs"
    clean.write_text("/// Fine.\npub fn a() {}\n", encoding="utf-8")
    assert check_doc_blocks.main([str(clean)]) == 0
    split = tmp_path / "split.rs"
    split.write_text("/// and a fragment.\npub fn a() {}\n", encoding="utf-8")
    assert check_doc_blocks.main([str(split)]) == 1


@pytest.mark.parametrize(
    "attribute",
    [
        '#[cfg_attr(feature = "query", doc = "- Any field: [`Pane::get`]")]\n',
        '#[cfg_attr(\n    feature = "query",\n    doc = "A ] inside a string."\n)]\n',
        '#[cfg_attr(\n    feature = "query",\n    doc = include_str!("details].md")\n)]\n',
        '#[cfg_attr(feature = "query", doc = r##"A ] and a "quote"."##)]\n',
    ],
)
def test_documentation_attributes_continue_the_same_block(tmp_path: Path, attribute: str) -> None:
    source = (
        "/// A pane handle.\n///\n" + attribute + "/// - Refresh the snapshot.\npub struct Pane;\n"
    )
    assert report(tmp_path, source) == []


@pytest.mark.parametrize(
    "attribute",
    [
        "#[cfg(doctest)]\n",
        '#[cfg(feature = "documentation")]\n',
        '#[cfg_attr(feature = "documentation", allow(dead_code))]\n',
        '#[cfg_attr(\n    feature = "query",\n    allow(dead_code)\n)]\n',
    ],
)
def test_non_documentation_attributes_still_expose_misplaced_blocks(
    tmp_path: Path, attribute: str
) -> None:
    problems = report(tmp_path, attribute + "/// A pane handle.\npub struct Pane;\n")
    assert any("sits below an attribute" in problem for problem in problems)


def test_a_doc_string_cannot_hide_a_misplaced_block(tmp_path: Path) -> None:
    source = (
        '#[cfg_attr(feature = "doc = text", allow(dead_code))]\n/// A handle.\npub struct Pane;\n'
    )
    assert any("sits below an attribute" in problem for problem in report(tmp_path, source))


def test_a_fragment_after_a_documented_item_is_still_a_new_summary(tmp_path: Path) -> None:
    source = (
        '/// A handle.\n#[cfg_attr(feature = "query", doc = "More details.")]\npub struct Pane;\n'
        "/// and the tail of another item.\npub struct Window;\n"
    )
    (problem,) = report(tmp_path, source)
    assert "opens mid-sentence" in problem
