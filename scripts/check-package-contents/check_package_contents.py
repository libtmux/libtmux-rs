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
  `libtmux`, `libtmux` without its default features has no optional
  dependency, and neither `libtmux-core` nor a blocking-only `libtmux` resolves
  Tokio.

`--build` first packages the five crates with `cargo package --locked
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
from collections.abc import Iterable, Iterator, Mapping, Sequence
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[2]

CRATES = {
    "libtmux": "crates/libtmux",
    "libtmux-core": "crates/libtmux-core",
    "libtmux-macros": "crates/libtmux-macros",
    "tmux-mcp": "crates/tmux-mcp",
    "tmux-workspace": "crates/tmux-workspace",
}

# Each crate ships its own CHANGELOG.md, so a reader of the packaged crate has
# the history of that crate.
#
# The `libtmux` front page links docs/design.md and names the examples, and the
# two driver guides are the module documentation of `libtmux::blocking` and
# `libtmux::tokio`, so each ships or those references break for anyone reading
# the packaged crate. A source file from each driver proves that both ship; the
# schema and fixtures are what the Tokio filter tests read. The MCP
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
        "docs/adr/0001-native-blocking-and-tokio.md",
        "docs/blocking.md",
        "docs/contracts.md",
        "docs/design.md",
        "docs/findings.md",
        "docs/format-catalog.md",
        "docs/pane-output.md",
        "docs/tokio-design.md",
        "docs/tokio.md",
        "examples/*.rs",
        "examples/api_mixed.rs",
        "examples/api/manifest.json",
        "examples/api/consumer.toml",
        "examples/api-tokio/README.md",
        "examples/api-tokio/manifest.json",
        "examples/api-tokio/consumer.toml",
        "libtmux-macros-README.md",
        "schema/*.json",
        "src/blocking/supervisor.rs",
        "src/tokio/mod.rs",
        "tests/fixtures/filter-v1/*.json",
        "tests/fixtures/dialect-v1/*.json",
    ],
    "libtmux-core": [
        "CHANGELOG.md",
        "LICENSE-APACHE",
        "LICENSE-MIT",
        "README.md",
        "src/receipt.rs",
        "src/new_session.rs",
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

CRATE_NAME = r"\b(" + "|".join(re.escape(name) for name in CRATES) + r")(?![\w-])"
MANIFEST_LINE = re.compile(CRATE_NAME + r'\s*=\s*(?:\{[^}]*version\s*=\s*)?"([^"]+)"')
CARGO_COMMAND = re.compile(r"\bcargo (?:\+[\w.-]+ )?(add|b?install) ([^\n`;&|]+)")
LINK = re.compile(r"\]\(([^)]+)\)")
JOINED_LINES = re.compile(r"\\\n\s*")
SANDBOX_TEST = re.compile(r"^tests/sandbox_.*\.rs$", re.MULTILINE)


class ReaderDependency(NamedTuple):
    crate: str
    requirement: str
    installer: str = ""
    locked: bool = False


def documented_versions(text: str) -> Iterator[ReaderDependency]:
    """Read the requirement a reader gives Cargo, including its exact-pin operator."""
    text = JOINED_LINES.sub(" ", text)
    for match in MANIFEST_LINE.finditer(text):
        yield ReaderDependency(match[1], match[2])
    for command, options in CARGO_COMMAND.findall(text):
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
    """The sandbox canary and runner tests assert a `.cargo/config.toml` a package does not have.

    `tests/sandbox_doctest.md` is not one of them: it is documentation that
    the library includes, so it ships.
    """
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


def rows_with(rows: Iterable[str], prefixes: tuple[str, ...]) -> list[str]:
    """The `cargo tree` rows for the named packages, as `name vX.Y.Z` lines."""
    return [row for row in rows if row.startswith(prefixes)]


def edge_problems(resolved: Mapping[str, Sequence[str]]) -> list[str]:
    """What each resolved configuration may not contain, and what it has to.

    `resolved` maps a label to the normal-edge rows Cargo printed for it. The
    Tokio checks are not about the lockfile, which lists every optional
    dependency, but about what a consumer of that configuration resolves, so a
    forwarded `tokio?/feature` that wakes Tokio up in a blocking build shows
    here. A configuration that must have Tokio proves the check can see it: a
    changed row format would otherwise let every absence check pass.
    """
    problems = []
    optional = ("serde v", "serde_core v", "serde_derive v", "libtmux-macros v")
    for label in ("libtmux without default features",):
        problems += [
            f"{label} has normal edges to an optional dependency: {entry}"
            for entry in rows_with(resolved[label], optional)
        ]
    for label in (
        "libtmux-core",
        "libtmux-core with all features",
        "libtmux without default features",
        "libtmux with default features",
        "libtmux with only the blocking client",
    ):
        problems += [
            f"{label} resolves Tokio: {entry}" for entry in rows_with(resolved[label], ("tokio v",))
        ]
    problems += [
        f"libtmux with only the blocking client has query/regex dependency: {entry}"
        for entry in rows_with(
            resolved["libtmux with only the blocking client"], ("regex v", "caseless v")
        )
    ]
    if not rows_with(resolved["libtmux with only the Tokio client"], ("tokio v",)):
        problems.append("libtmux with only the Tokio client does not resolve Tokio")
    return problems


def check_edges() -> list[str]:
    """What the crates are allowed to depend on."""
    problems = []
    macros_edges = tree("--package", "libtmux-macros", "--edges", "normal,build")
    problems += [
        f"libtmux-macros has a normal or build edge to libtmux: {entry}"
        for entry in macros_edges
        if entry.startswith("libtmux v")
    ]

    def normal(*arguments: str) -> list[str]:
        return tree(*arguments, "--edges", "normal")

    resolved = {
        "libtmux-core": normal("--package", "libtmux-core"),
        "libtmux-core with all features": normal("--package", "libtmux-core", "--all-features"),
        "libtmux with default features": normal("--package", "libtmux"),
        "libtmux without default features": normal("--package", "libtmux", "--no-default-features"),
        "libtmux with only the blocking client": normal(
            "--package", "libtmux", "--no-default-features", "--features", "blocking"
        ),
        "libtmux with only the Tokio client": normal(
            "--package", "libtmux", "--no-default-features", "--features", "tokio"
        ),
    }
    return problems + edge_problems(resolved)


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
    problems += check_sandbox_tests(listings["libtmux"])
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
