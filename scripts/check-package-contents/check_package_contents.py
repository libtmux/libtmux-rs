#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Verify what the published crates contain.

    check_package_contents.py [--build]

Lists each published crate's tarball with `cargo package --list` and checks it:

- the files each crate's front page and tests depend on ship;
- no sandbox test ships, since a package has no `.cargo/config.toml` and no runner;
- a shipped document tells a reader to depend on the version this tree has;
- a relative link in a shipped document points at something else that ships;
- `libtmux` carries no macro source, `libtmux-macros` does not depend on
  `libtmux`, and `libtmux` without its default features has no optional
  dependency.

`--build` first packages the seven crates with `cargo package --locked
--all-features` into a fresh target directory, which `just package` runs.
Cargo treats staged registry versions as immutable, so a fresh target keeps a
same-version edit from reusing source an earlier run extracted. The package is
built with `--allow-dirty` so the check stays runnable mid-change; `cargo
publish` makes its own clean-tree check. Run from anywhere: the script changes
to the repository root.
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import tomllib
from collections.abc import Iterable, Iterator, Mapping, Sequence
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[2]

CRATES = {
    "libtmux": "crates/libtmux",
    "libtmux-core": "crates/libtmux-core",
    "libtmux-blocking": "crates/libtmux-blocking",
    "libtmux-tokio": "crates/libtmux-tokio",
    "libtmux-macros": "crates/libtmux-macros",
    "tmux-mcp": "crates/tmux-mcp",
    "tmux-workspace": "crates/tmux-workspace",
}

# Each crate ships its own CHANGELOG.md, so a reader of the packaged crate has
# the history of that crate.
#
# The `libtmux` front page links docs/design.md and names the examples, so both
# ship or those references break for anyone reading the packaged crate. The MCP
# front page names its examples too, but its planning notes under docs/
# deliberately do not ship: they are working material for this repository.
#
# The facade doctests the macro crate's README under the public name its
# examples import. Cargo follows the symlink when packaging the facade.
# `cli/bridge.py` is `include_str!`-ed into the binary, so a package missing it
# fails to build rather than to run. `cargo package`'s own verification build
# catches that, but only after compiling most of the dependency graph; this
# check fails in the time a file listing takes.
REQUIRED = {
    "libtmux": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "docs/design.md",
        "docs/adr/0001-native-blocking-and-tokio.md",
        "examples/api_mixed.rs",
        "examples/api/manifest.json",
        "examples/api/consumer.toml",
        "libtmux-macros-README.md",
    ],
    "libtmux-core": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "src/receipt.rs",
        "src/new_session.rs",
    ],
    "libtmux-blocking": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "src/supervisor.rs",
    ],
    "libtmux-tokio": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "docs/design.md",
        "docs/findings.md",
        "docs/format-catalog.md",
        "examples/*.rs",
        "examples/api/README.md",
        "examples/api/manifest.json",
        "examples/api/consumer.toml",
        "schema/*.json",
        "tests/fixtures/filter-v1/*.json",
        "tests/fixtures/dialect-v1/*.json",
    ],
    "libtmux-macros": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "tests/ui/pass/*.rs",
        "tests/ui/fail/*.rs",
        "tests/ui/fail/*.stderr",
    ],
    "tmux-mcp": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "examples/*.rs",
        "tests/snapshots/*",
    ],
    "tmux-workspace": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "docs/cli.md",
        "docs/library.md",
        "examples/*.rs",
        "tests/fixtures/tmuxp/*",
        "src/cli/bridge.py",
    ],
}

FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
CARGO_COMMAND = re.compile(r"\bcargo (?:\+[\w.-]+ )?(add|b?install) ([^\n`;&|]+)")
LINK = re.compile(r"\]\(([^)]+)\)")
JOINED_LINES = re.compile(r"\\\n\s*")
SANDBOX_TEST = re.compile(r"^tests/sandbox_", re.MULTILINE)


class ReaderDependency(NamedTuple):
    crate: str
    requirement: str
    installer: str = ""
    locked: bool = False


def documented_manifests(text: str) -> Iterator[Mapping[str, object]]:
    """Read a manifest fragment or TOML examples in Markdown and rustdoc."""
    try:
        manifest = tomllib.loads(text)
    except tomllib.TOMLDecodeError:
        pass
    else:
        yield manifest
        return

    lines = iter(text.splitlines())
    for line in lines:
        opening = FENCE.fullmatch(line)
        if opening is None:
            continue
        marker = opening[1]
        language = opening[2].strip().split(maxsplit=1)
        body = []
        for line in lines:
            closing = FENCE.fullmatch(line)
            if closing and closing[1].startswith(marker) and not closing[2].strip():
                break
            body.append(line)
        if language and language[0] != "toml":
            continue
        try:
            yield tomllib.loads("\n".join(body))
        except tomllib.TOMLDecodeError:
            if language:
                raise


def dependency_tables(manifest: Mapping[str, object]) -> Iterator[Mapping[str, object]]:
    """Give bare snippets and Cargo dependency tables the same treatment."""
    yield manifest
    scopes = [manifest]
    targets = manifest.get("target")
    if isinstance(targets, dict):
        scopes.extend(scope for scope in targets.values() if isinstance(scope, dict))
    for scope in scopes:
        for key in ("dependencies", "dev-dependencies", "build-dependencies"):
            table = scope.get(key)
            if isinstance(table, dict):
                yield table
    workspace = manifest.get("workspace")
    if isinstance(workspace, dict) and isinstance(table := workspace.get("dependencies"), dict):
        yield table


def documented_versions(text: str) -> Iterator[ReaderDependency]:
    """Read the requirement a reader gives Cargo, including its exact-pin operator."""
    for manifest in documented_manifests(text):
        for table in dependency_tables(manifest):
            for key, entry in table.items():
                if isinstance(entry, dict):
                    crate, version = entry.get("package", key), entry.get("version")
                else:
                    crate, version = key, entry
                if isinstance(crate, str) and crate in CRATES and isinstance(version, str):
                    yield ReaderDependency(crate, version)
    for command, options in CARGO_COMMAND.findall(JOINED_LINES.sub(" ", text)):
        arguments = iter(shlex.split(options))
        packages: list[tuple[str, str]] = []
        version = ""
        locked = False
        for argument in arguments:
            flag, equals, value = argument.partition("=")
            if flag == "--version":
                version = value if equals else next(arguments, "")
            elif argument == "--locked":
                locked = True
            elif flag in {
                "--features",
                "--root",
                "--path",
                "--registry",
                "--rename",
                "-p",
                "--package",
            }:
                if not equals:
                    next(arguments, None)
            else:
                crate, _, requirement = argument.partition("@")
                if crate in CRATES:
                    packages.append((crate, requirement))
        for crate, requirement in packages:
            yield ReaderDependency(
                crate, version or requirement, "" if command == "add" else command, locked
            )


def check_versions(
    root: Path, name: str, listing: Iterable[str], versions: Mapping[str, str]
) -> list[str]:
    """Each shipped document names the version of the crate it mentions in this tree.

    Each reference is checked against the version of the crate it names, not
    against one crate's version: `tmux-mcp` carries its own, so a document that
    mentions both cannot be right about both otherwise.
    """
    problems = []
    for doc in listing:
        path = root / doc
        if path.suffix not in {".md", ".rs"} or not path.is_file():
            continue
        content = path.read_text(encoding="utf-8", errors="replace")
        if path.suffix == ".rs":
            content = "\n".join(
                line[3:]
                for line in map(str.lstrip, content.splitlines())
                if line.startswith(("///", "//!"))
            )
        try:
            references = list(documented_versions(content))
        except tomllib.TOMLDecodeError as error:
            problems.append(f"{name} ships {doc} with an invalid TOML example ({error})")
            continue
        except ValueError as error:
            problems.append(f"{name} ships {doc} with an invalid Cargo command ({error})")
            continue
        for reference in references:
            crate, requirement, installer, locked = reference
            expected = versions[crate]
            if not requirement and (path.name == "CHANGELOG.md" or "-" not in expected):
                continue
            location = f"{name} ships {doc}, which"
            if requirement.removeprefix("=") != expected:
                problems.append(
                    f"{location} tells the reader to depend on "
                    f"{crate} {requirement or '(unversioned)'}, not {expected}"
                )
            elif "-" in expected:
                if not installer and requirement != "=" + expected:
                    problems.append(
                        f"{location} needs an exact requirement for {crate}: ={expected}"
                    )
                elif installer == "install" and not locked:
                    problems.append(
                        f"{location} needs --locked to install {crate} on its Rust floor"
                    )
    return problems


def resolve_link(root: Path, doc: str, target: str) -> str | None:
    """The path a link takes in the tarball, or `None` for what is not a file path.

    A link is judged by the path it takes in the tarball rather than by where a
    symlink points in the working tree: the per-crate LICENSE files are
    symlinks, and `cargo package` writes them out as real files, so the sibling
    path is the one that has to resolve.

    >>> resolve_link(Path("/crate"), "docs/a.md", "../README.md#top")
    'README.md'
    >>> resolve_link(Path("/crate"), "README.md", "https://example.com") is None
    True
    >>> resolve_link(Path("/crate"), "README.md", "#section") is None
    True
    """
    # Skip URLs and same-page anchors, which resolve to no file, and rustdoc
    # intra-doc paths such as `crate::command`, which the `-D warnings`
    # documentation build resolves instead.
    if target.startswith(("http://", "https://", "#")) or "::" in target:
        return None
    target = target.split("#", 1)[0]
    if not target:
        return None
    joined = os.path.normpath(os.path.join(root, os.path.dirname(doc), target))
    return os.path.relpath(joined, root)


def check_links(root: Path, name: str, listing: Sequence[str]) -> list[str]:
    """A relative link in a shipped document has to point at something else that ships.

    A file that exists in the working tree but is left out of `include` reads
    fine here and 404s in the tarball and on docs.rs, which is the one place
    nobody checks.
    """
    shipped = set(listing)
    problems = []
    for doc in listing:
        path = root / doc
        if not doc.endswith(".md") or not path.is_file():
            continue
        for link in LINK.findall(path.read_text(encoding="utf-8", errors="replace")):
            resolved = resolve_link(root, doc, link)
            if resolved is not None and resolved not in shipped:
                target = link.split("#", 1)[0]
                problems.append(
                    f"{name} ships {doc}, which links {target} -> {resolved}, which it does not ship"
                )
    return problems


def required_files(root: Path, patterns: Sequence[str]) -> tuple[list[str], list[str]]:
    """The files the patterns match, relative to `root`, and the literal ones that are absent."""
    present: list[str] = []
    absent: list[str] = []
    for pattern in patterns:
        matches = sorted(glob.glob(pattern, root_dir=root))
        if matches:
            present.extend(matches)
        elif not any(character in pattern for character in "*?["):
            absent.append(pattern)
    return present, absent


def check_required(
    root: Path, name: str, listing: Iterable[str], patterns: Sequence[str]
) -> list[str]:
    """Every file the crate depends on is in its tarball."""
    present, absent = required_files(root, patterns)
    if not present:
        return [f"{name}: expected packaged files are missing from the working tree"]
    shipped = set(listing)
    problems = [f"{name}: {path} is missing from the working tree" for path in absent]
    problems += [f"{name} package is missing {path}" for path in present if path not in shipped]
    return problems


def check_sandbox_tests(listing: Iterable[str]) -> list[str]:
    """The sandbox canary and runner tests assert a `.cargo/config.toml` a package does not have."""
    shipped = [entry for entry in listing if SANDBOX_TEST.match(entry)]
    if not shipped:
        return []
    return ["libtmux package ships sandbox tests:\n" + "\n".join(shipped)]


def cargo(*arguments: str) -> str:
    result = subprocess.run(
        ["cargo", *arguments], cwd=ROOT, capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        sys.stderr.write(result.stderr)
        raise SystemExit(result.returncode)
    return result.stdout


def package_listing(crate: str) -> list[str]:
    output = cargo("package", "--locked", "--allow-dirty", "--package", crate, "--list")
    return output.splitlines()


def crate_versions() -> dict[str, str]:
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--no-deps"))
    versions = {
        package["name"]: package["version"]
        for package in metadata["packages"]
        if package["name"] in CRATES
    }
    for crate in CRATES:
        if crate not in versions:
            raise SystemExit(f"could not read the version of {crate}")
    return versions


def tree(*arguments: str) -> list[str]:
    return cargo("tree", "--locked", *arguments, "--prefix", "none").splitlines()


def check_edges() -> list[str]:
    """What the crates are allowed to depend on."""
    problems = []
    macros_edges = tree("--package", "libtmux-macros", "--edges", "normal,build")
    problems += [
        f"libtmux-macros has a normal or build edge to libtmux: {entry}"
        for entry in macros_edges
        if entry.startswith("libtmux v")
    ]
    core_edges = tree("--package", "libtmux", "--no-default-features", "--edges", "normal")
    optional = ("serde v", "serde_core v", "serde_derive v", "libtmux-macros v")
    problems += [
        f"libtmux default-free normal edges contain an optional dependency: {entry}"
        for entry in core_edges
        if entry.startswith(optional)
    ]
    return problems


def build_packages() -> int:
    """Package every published crate into a fresh target directory."""
    packages = [argument for crate in CRATES for argument in ("--package", crate)]
    with tempfile.TemporaryDirectory(prefix="libtmux-package.") as target:
        return subprocess.run(
            ["cargo", "package", "--locked", "--allow-dirty", *packages, "--all-features"],
            env={**os.environ, "CARGO_TARGET_DIR": target},
            check=False,
        ).returncode


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Verify what the published crates contain.")
    parser.add_argument(
        "--build", action="store_true", help="package the crates into a fresh target first"
    )
    arguments = parser.parse_args(argv)
    os.chdir(ROOT)
    if arguments.build and (status := build_packages()) != 0:
        return status
    listings = {crate: package_listing(crate) for crate in CRATES}
    versions = crate_versions()
    problems = check_versions(ROOT, "libtmux-rs", ["README.md"], versions)
    for crate, directory in CRATES.items():
        root = ROOT / directory
        listing = listings[crate]
        problems += check_required(root, crate, listing, REQUIRED[crate])
        problems += check_versions(root, crate, listing, versions)
        problems += check_links(root, crate, listing)
    problems += check_sandbox_tests(listings["libtmux-tokio"])
    problems += [
        f"libtmux package contains macro source: {entry}"
        for entry in listings["libtmux"]
        if entry.startswith("libtmux-macros/")
    ]
    problems += check_edges()
    for problem in problems:
        print(problem, file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    raise SystemExit(main())
