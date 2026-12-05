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
    "libtmux-blocking": "0.1.2",
    "libtmux-tokio": "0.1.2",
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
        ("cargo add libtmux-tokio", False),
        ("cargo add libtmux-tokio@0.2.0-alpha.1", False),
        ("cargo add libtmux-tokio@=0.2.0-alpha.1", True),
        ('cargo add "libtmux-tokio@0.2.0-alpha.1"', False),
        ("cargo add 'libtmux-tokio@=0.2.0-alpha.1'", True),
        ("cargo add tempfile@3 libtmux-core@0.2.0-alpha.1", False),
        ('libtmux-tokio = { version = "0.2.0-alpha.1" }', False),
        ('libtmux-tokio = { version = "=0.2.0-alpha.1" }', True),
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


@pytest.mark.parametrize(
    "declaration",
    [
        "[dependencies]\nlibtmux = 'PIN'",
        '[dependencies]\n"libtmux" = "PIN"',
        "[dependencies]\nlibtmux = { version = 'PIN', features = ['plan'] }",
        "[dev-dependencies]\nreader = { version = 'PIN', package = 'libtmux' }",
        "[build-dependencies.libtmux]\nversion = 'PIN'",
        "[workspace.dependencies]\nlibtmux = 'PIN'",
        "[target.'cfg(unix)'.dependencies]\nlibtmux = 'PIN'",
    ],
)
def test_toml_dependency_forms_obey_the_same_prerelease_rule(
    tmp_path: Path, declaration: str
) -> None:
    versions = VERSIONS | {"libtmux": "0.2.0-alpha.1"}
    for requirement in ("=0.2.0-alpha.1", "0.2.0-alpha.1"):
        manifest = declaration.replace("PIN", requirement)
        listing = tree(tmp_path, {"README.md": f"Build the reader.\n\n```toml\n{manifest}\n```\n"})
        problems = check.check_versions(tmp_path, "libtmux", listing, versions)
        expected = (
            []
            if requirement.startswith("=")
            else [
                "libtmux ships README.md, which needs an exact requirement for libtmux: =0.2.0-alpha.1"
            ]
        )
        assert problems == expected


def test_prose_and_shell_values_are_not_toml_dependencies(tmp_path: Path) -> None:
    readme = (
        'The string libtmux = "example" is data.\n\n'
        '```bash\nlibtmux="example"\ncargo add libtmux@0.1.1\n```\n\n'
        '```toml\n[package.metadata]\nlibtmux = "example"\n'
        '# libtmux = "also data"\n```\n'
    )
    listing = tree(tmp_path, {"README.md": readme})
    assert check.check_versions(tmp_path, "libtmux", listing, VERSIONS) == [
        "libtmux ships README.md, which tells the reader to depend on libtmux 0.1.1, not 0.1.2"
    ]


def test_path_only_and_workspace_dependencies_do_not_name_a_release(tmp_path: Path) -> None:
    readme = (
        "```toml\n[dependencies]\nlibtmux = { path = '../libtmux' }\n"
        "libtmux-tokio = { workspace = true }\n```\n"
    )
    listing = tree(tmp_path, {"README.md": readme})
    versions = dict.fromkeys(VERSIONS, "0.2.0-alpha.1")
    assert check.check_versions(tmp_path, "libtmux", listing, versions) == []


def test_invalid_toml_reports_the_document_and_grammar(tmp_path: Path) -> None:
    listing = tree(tmp_path, {"README.md": "```toml\n[dependencies]\nlibtmux = {\n```\n"})
    (problem,) = check.check_versions(tmp_path, "libtmux", listing, VERSIONS)
    assert problem.startswith("libtmux ships README.md with an invalid TOML example")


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


@pytest.mark.parametrize("crate", ["libtmux-core", "libtmux-blocking", "libtmux-tokio"])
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
