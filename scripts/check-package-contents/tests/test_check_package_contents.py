"""Each way a tarball can go wrong is reported, and a sound one is not."""

from __future__ import annotations

import subprocess
from pathlib import Path

import check_package_contents as check
import pytest

VERSIONS = {
    "libtmux": "0.1.2",
    "libtmux-macros": "0.1.2",
    "libtmux-core": "0.1.2",
    "tmux-mcp": "0.2.0",
    "tmux-workspace": "0.1.2",
}


def tree(root: Path, files: dict[str, str]) -> list[str]:
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    return sorted(files)


def test_a_document_naming_the_current_version_passes(tmp_path: Path) -> None:
    listing = tree(tmp_path, {"README.md": 'libtmux = "0.1.2"\ntmux-mcp = "0.2.0"\n'})
    assert check.check_versions(tmp_path, "libtmux", listing, VERSIONS) == []


@pytest.mark.parametrize(
    ("instruction", "valid"),
    [
        ("cargo add libtmux", False),
        ("cargo add libtmux@0.2.0-alpha.1", False),
        ("cargo add libtmux@=0.2.0-alpha.1", True),
        ('cargo add "libtmux@0.2.0-alpha.1"', False),
        ("cargo add 'libtmux@=0.2.0-alpha.1'", True),
        ("cargo add tempfile@3 libtmux-core@0.2.0-alpha.1", False),
        ('libtmux = { version = "0.2.0-alpha.1" }', False),
        ('libtmux = { version = "=0.2.0-alpha.1" }', True),
        ("cargo install tmux-mcp --version =0.2.0-alpha.1", False),
        ("cargo install tmux-mcp --version =0.2.0-alpha.1 --locked", True),
        ("cargo +1.88.0 install --locked tmux-mcp --version=0.2.0-alpha.1", True),
        ('cargo +1.88.0 install "tmux-mcp" --version "=0.2.0-alpha.1"', False),
        ('cargo install --locked "tmux-mcp" --version "=0.2.0-alpha.1"', True),
        ("cargo install --root ./bin tmux-mcp --version=0.2.0-alpha.1", False),
        ("cargo binstall tmux-mcp --version 0.2.0-alpha.1", True),
    ],
)
def test_a_reader_gets_the_documented_prerelease(
    tmp_path: Path, instruction: str, valid: bool
) -> None:
    listing = tree(tmp_path, {"README.md": instruction})
    versions = dict.fromkeys(VERSIONS, "0.2.0-alpha.1")
    problems = check.check_versions(tmp_path, "libtmux", listing, versions)
    assert (problems == []) == valid, problems


def test_a_stale_version_names_the_document_and_the_crate(tmp_path: Path) -> None:
    listing = tree(tmp_path, {"README.md": "cargo add libtmux@0.1.1\n"})
    (problem,) = check.check_versions(tmp_path, "libtmux", listing, VERSIONS)
    assert problem == (
        "libtmux ships README.md, which tells the reader to depend on libtmux 0.1.1, not 0.1.2"
    )


def test_each_crate_is_held_to_its_own_version(tmp_path: Path) -> None:
    text = 'libtmux = "0.1.2"\ncargo install tmux-mcp \\\n  --version 0.1.2\n'
    listing = tree(tmp_path, {"README.md": text})
    (problem,) = check.check_versions(tmp_path, "tmux-mcp", listing, VERSIONS)
    assert "tmux-mcp 0.1.2, not 0.2.0" in problem


@pytest.mark.parametrize("crate", ["libtmux-core", "libtmux"])
def test_rustdoc_manifest_examples_check_the_named_crate(tmp_path: Path, crate: str) -> None:
    declaration = f'{crate} = {{ version = "0.1", features = ["test-support"] }}'
    listing = tree(
        tmp_path,
        {"src/test.rs": f"//! ```toml\n//! {declaration}\n//! ```\n// {declaration}\n"},
    )
    (problem,) = check.check_versions(tmp_path, crate, listing, VERSIONS)
    assert f"src/test.rs, which tells the reader to depend on {crate} 0.1, not 0.1.2" in problem


def test_a_link_to_a_file_that_ships_passes(tmp_path: Path) -> None:
    listing = tree(tmp_path, {"README.md": "[d](docs/design.md#why)\n", "docs/design.md": "x\n"})
    assert check.check_links(tmp_path, "libtmux", listing) == []


def test_a_link_to_a_file_left_out_of_the_package_is_named(tmp_path: Path) -> None:
    tree(tmp_path, {"README.md": "[d](docs/design.md)\n", "docs/design.md": "x\n"})
    (problem,) = check.check_links(tmp_path, "libtmux", ["README.md"])
    assert problem == (
        "libtmux ships README.md, which links docs/design.md -> docs/design.md, which it does not ship"
    )


def test_a_link_is_resolved_from_its_own_directory(tmp_path: Path) -> None:
    listing = tree(tmp_path, {"docs/a.md": "[up](../README.md)\n", "README.md": "x\n"})
    assert check.check_links(tmp_path, "libtmux", listing) == []


def test_urls_anchors_and_intra_doc_paths_are_not_files(tmp_path: Path) -> None:
    text = "[a](https://example.com) [b](#top) [c](crate::command) [d](http://x)\n"
    listing = tree(tmp_path, {"README.md": text})
    assert check.check_links(tmp_path, "libtmux", listing) == []


def test_a_required_file_missing_from_the_package_is_named(tmp_path: Path) -> None:
    tree(tmp_path, {"CHANGELOG.md": "x\n", "examples/a.rs": "x\n", "examples/b.rs": "x\n"})
    problems = check.check_required(
        tmp_path, "libtmux", ["CHANGELOG.md", "examples/a.rs"], ["CHANGELOG.md", "examples/*.rs"]
    )
    assert problems == ["libtmux package is missing examples/b.rs"]


def test_a_required_literal_absent_from_the_tree_is_named(tmp_path: Path) -> None:
    tree(tmp_path, {"CHANGELOG.md": "x\n"})
    problems = check.check_required(
        tmp_path, "libtmux", ["CHANGELOG.md"], ["CHANGELOG.md", "README.md"]
    )
    assert problems == ["libtmux: README.md is missing from the working tree"]


def test_patterns_that_match_nothing_do_not_make_the_check_vacuous(tmp_path: Path) -> None:
    problems = check.check_required(tmp_path, "libtmux", [], ["examples/*.rs"])
    assert problems == ["libtmux: expected packaged files are missing from the working tree"]


def test_a_shipped_sandbox_test_is_named() -> None:
    listing = ["src/lib.rs", "tests/sandbox_runner.rs", "tests/sandbox_canary.rs"]
    (problem,) = check.check_sandbox_tests(listing)
    assert "tests/sandbox_runner.rs" in problem
    assert check.check_sandbox_tests(["src/lib.rs", "tests/server.rs"]) == []


def test_the_sandbox_doctest_page_is_documentation_and_ships() -> None:
    assert check.check_sandbox_tests(["src/lib.rs", "tests/sandbox_doctest.md"]) == []


CLEAN_EDGES = {
    "libtmux-core": ["libtmux-core v0.2.0", "libtmux-macros v0.2.0"],
    "libtmux-core with all features": ["libtmux-core v0.2.0", "regex v1.0.0"],
    "libtmux with default features": ["libtmux v0.2.0", "regex v1.0.0"],
    "libtmux without default features": ["libtmux v0.2.0", "libtmux-core v0.2.0"],
    "libtmux with only the blocking client": ["libtmux v0.2.0", "rustix v1.0.0"],
    "libtmux with only the Tokio client": ["libtmux v0.2.0", "tokio v1.0.0"],
}


def test_the_dependency_edges_of_a_sound_tree_pass() -> None:
    assert check.edge_problems(CLEAN_EDGES) == []


@pytest.mark.parametrize(
    ("label", "row", "message"),
    [
        ("libtmux-core", "tokio v1.0.0", "libtmux-core resolves Tokio"),
        ("libtmux with default features", "tokio v1.0.0", "default features resolves Tokio"),
        (
            "libtmux with only the blocking client",
            "tokio v1.0.0",
            "only the blocking client resolves Tokio",
        ),
        (
            "libtmux with only the blocking client",
            "regex v1.0.0",
            "has query/regex dependency",
        ),
        (
            "libtmux without default features",
            "serde v1.0.0",
            "has normal edges to an optional dependency",
        ),
    ],
)
def test_each_forbidden_dependency_edge_is_named(label: str, row: str, message: str) -> None:
    resolved = {**CLEAN_EDGES, label: [*CLEAN_EDGES[label], row]}
    (problem,) = check.edge_problems(resolved)
    assert message in problem


def test_a_tokio_build_that_resolves_no_tokio_fails_the_positive_control() -> None:
    resolved = {**CLEAN_EDGES, "libtmux with only the Tokio client": ["libtmux v0.2.0"]}
    assert check.edge_problems(resolved) == [
        "libtmux with only the Tokio client does not resolve Tokio"
    ]


def test_the_required_lists_name_files_this_tree_has() -> None:
    for crate, directory in check.CRATES.items():
        present, absent = check.required_files(check.ROOT / directory, check.REQUIRED[crate])
        assert present, crate
        assert absent == [], crate


def test_building_packages_every_crate_into_a_target_of_its_own(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    calls: list[tuple[list[str], dict[str, str]]] = []

    def fake_run(
        argv: list[str], env: dict[str, str], check: bool
    ) -> subprocess.CompletedProcess[str]:
        calls.append((argv, env))
        return subprocess.CompletedProcess(argv, 0)

    monkeypatch.setattr(check.subprocess, "run", fake_run)
    assert check.build_packages() == 0
    assert check.build_packages() == 0
    (argv, env), (_, other_env) = calls
    assert argv[:2] == ["cargo", "package"]
    named = [argv[index + 1] for index, word in enumerate(argv) if word == "--package"]
    assert named == list(check.CRATES)
    assert env["CARGO_TARGET_DIR"] != other_env["CARGO_TARGET_DIR"]
