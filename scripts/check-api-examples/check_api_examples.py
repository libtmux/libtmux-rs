#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Validate complete API programs against the recorded native public surface.

    check_api_examples.py [--output FILE]

Reads the Tokio and mixed-runtime API example manifests of the `libtmux`
package and checks each complete program against the inventory of the crate
that defines its targets. `--output` writes complete source and hashes.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from pathlib import Path, PurePosixPath

PACKAGE = "libtmux"
MIXED = "api"
TOKIO = "api-tokio"
MIXED_RECIPE = f"crates/{PACKAGE}/docs/tokio.md"
MANIFEST = Path(f"crates/{PACKAGE}/examples/{MIXED}/manifest.json")
MANIFESTS = (TOKIO, MIXED)
INVENTORY = f"crates/{PACKAGE}/docs/public-api.txt"
PACKAGES = ("libtmux-core", PACKAGE)


def source_file(root: Path, path: str) -> dict[str, str]:
    """Read a complete UTF-8 source file inside the selected checkout."""
    relative = PurePosixPath(path)
    if relative.is_absolute() or ".." in relative.parts:
        raise ValueError(f"source path leaves checkout: {path}")
    source = (root / path).resolve()
    if not source.is_relative_to(root.resolve()):
        raise ValueError(f"source path leaves checkout: {path}")
    data = source.read_bytes()
    if not data or not data.endswith(b"\n") or b"\r" in data:
        raise ValueError(f"source file must have complete LF-terminated lines: {path}")
    return {
        "sourceFile": path,
        "code": data.decode("utf-8"),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def native_inventory(root: Path, package: str) -> tuple[dict[str, str], set[str]]:
    """Read one package's recorded declarations without borrowing another's names."""
    path = f"crates/{package}/docs/public-api.txt"
    if not (root / path).is_file():
        raise ValueError(f"missing native public inventory: {path}")
    inventory = source_file(root, path)
    native = set(re.findall(r"^\w+ (\w+(?:::\w+)*)(?=[<(: ]|$)", inventory["code"], re.MULTILINE))
    if not native:
        raise ValueError(f"native public inventory has no declarations: {path}")
    return inventory, native


FENCE = re.compile(
    r"^[ \t]*(`{3,}|~{3,})([^\n]*)\n(.*?)^[ \t]*\1[ \t]*$",
    re.MULTILINE | re.DOTALL,
)
SHELL_LIFECYCLE = re.compile(
    r"\b(?:mktemp|trap)\s|\bTMUX_TMPDIR=|\$\{?socket\b|\[\s+-S\s"
    r"|\bmkdir\s+.*libtmux-rs-(?:dev|test)"
    r"|\btmux\s+(?:-[SLN]|new-session|start-server|kill-server|display-message|list-sessions)"
)
TMUX_PROCESS = re.compile(r'\bCommand::new\(\s*"(?:[^"]*/)?tmux"\s*\)')


def check_launchers(root: Path) -> None:
    """Keep shell lifecycle steps out of examples and the commands that run them."""
    paths = (
        "README.md",
        "crates/*/*.md",
        "crates/*/docs/**/*.md",
        "crates/*/examples/**/*.md",
        "crates/*/examples/**/*.rs",
        "crates/*/src/**/*.rs",
    )
    failures = []
    for pattern in paths:
        for path in sorted(root.glob(pattern)):
            relative = path.relative_to(root)
            code = path.read_text()
            if path.suffix == ".rs":
                if "examples" in relative.parts and TMUX_PROCESS.search(code):
                    failures.append(f"{relative} starts tmux directly")
                code = re.sub(r"^[ \t]*//[/!] ?", "", code, flags=re.MULTILINE)
            for block in FENCE.finditer(code):
                if block[2].strip() not in {"", "console", "sh", "bash", "shell", "zsh"}:
                    continue
                if match := SHELL_LIFECYCLE.search(block[3]):
                    line = code.count("\n", 0, block.start(3) + match.start()) + 1
                    failures.append(f"{relative}:{line} needs shell setup")
    if failures:
        raise ValueError("Use the Rust server API in examples:\n" + "\n".join(failures))


def expected_run_command(root: Path, *, directory: str) -> str:
    """Use one Cargo command for every standalone example."""
    run = "cargo run --quiet"
    if directory == MIXED:
        guide = source_file(root, MIXED_RECIPE)["code"]
        checkout = f"$ {run} -p {PACKAGE} --example api_mixed --features tokio"
        commands = [block[3].strip() for block in FENCE.finditer(guide) if block[2] == "console"]
        if commands.count(checkout) != 1:
            raise ValueError(f"expected one mixed-reader command in {MIXED_RECIPE}")
    return run


def validate(
    root: Path,
    manifest: dict,
    *,
    directory: str = MIXED,
    inventories: dict[str, tuple[dict[str, str], set[str]]] | None = None,
) -> dict:
    """Check explicit native targets and return the exact displayed file hashes."""
    keys = {
        "schemaVersion",
        "language",
        "nativeInventory",
        "setupFiles",
        "programFileName",
        "runCommand",
        "examples",
    }
    if set(manifest) != keys or manifest["schemaVersion"] != 1:
        raise ValueError("unsupported API example manifest schema")
    if (
        manifest["language"] != "rust"
        or manifest["nativeInventory"] != INVENTORY
        or manifest["programFileName"] != "src/main.rs"
        or manifest["runCommand"] != expected_run_command(root, directory=directory)
    ):
        raise ValueError("unexpected Rust example setup")
    if inventories is None:
        inventories = {package: native_inventory(root, package) for package in PACKAGES}
    inventory, _ = inventories[PACKAGE]
    setup = []
    names = set()
    for item in manifest["setupFiles"]:
        if set(item) != {"sourceFile", "name"} or item["name"] in names:
            raise ValueError("invalid or duplicate setup file")
        if item["name"] not in {"Cargo.toml", "rust-toolchain.toml"}:
            raise ValueError(f"unexpected setup filename: {item['name']}")
        names.add(item["name"])
        setup.append({**source_file(root, item["sourceFile"]), "name": item["name"]})
    if names != {"Cargo.toml", "rust-toolchain.toml"}:
        raise ValueError("both Cargo and toolchain setup files are required")
    consumer = f"crates/{PACKAGE}/examples/{directory}/consumer.toml"
    if {item["sourceFile"] for item in setup if item["name"] == "Cargo.toml"} != {consumer}:
        raise ValueError(f"the Cargo setup file must be {consumer}")
    examples = []
    identifiers = set()
    targets = set()
    files = set()
    for item in manifest["examples"]:
        if set(item) != {
            "id",
            "title",
            "description",
            "sourceFile",
            "cargoExample",
            "targets",
            "expectedOutput",
        }:
            raise ValueError("unsupported API example fields")
        if not re.fullmatch(r"rust-[a-z]+", item["id"]) or item["id"] in identifiers:
            raise ValueError(f"invalid or duplicate example ID: {item['id']}")
        identifiers.add(item["id"])
        if not all(
            isinstance(item[key], str) and item[key].strip()
            for key in ["title", "description", "expectedOutput"]
        ):
            raise ValueError(f"example prose or expected output is empty: {item['id']}")
        name = item["id"].removeprefix("rust-")
        if (
            item["cargoExample"] != f"api_{name}"
            or item["sourceFile"] != f"crates/{PACKAGE}/examples/api_{name}.rs"
            or item["sourceFile"] in files
        ):
            raise ValueError(f"unexpected or duplicate program file: {item['id']}")
        files.add(item["sourceFile"])
        if not isinstance(item["targets"], list) or not item["targets"]:
            raise ValueError(f"example has no native targets: {item['id']}")
        for target in item["targets"]:
            defining = target.split("::", 1)[0].replace("_", "-")
            found = inventories.get(defining)
            if found is None or target not in found[1]:
                raise ValueError(f"unknown native target: {target}")
            if target in targets:
                raise ValueError(f"duplicate native target: {target}")
            targets.add(target)
        program = source_file(root, item["sourceFile"])
        code = program["code"]
        if re.search(r"/tmp/libtmux-rs-(?:dev|test)\b", code):
            raise ValueError(f"program uses a repository socket root: {item['id']}")
        main = re.search(r"\b(async\s+)?fn\s+main\s*\(\s*\)", code)
        if main is None or (main[1] is not None and "#[tokio::main" not in code):
            raise ValueError(f"program has no displayed entrypoint: {item['id']}")
        if re.search(
            r"\binclude(?:_str|_bytes)?!|^\s*mod\s+\w+\s*;|use\s+(?:crate|super)::",
            code,
            re.MULTILINE,
        ):
            raise ValueError(f"program depends on a hidden source helper: {item['id']}")
        examples.append({**item, "files": [*setup, {**program, "name": "src/main.rs"}]})
    if not examples:
        raise ValueError("manifest has no complete API examples")
    return {"nativeInventorySha256": inventory["sha256"], "examples": examples}


def validate_workspace(root: Path) -> dict:
    """Validate both manifests, and that together they own every program on disk."""
    check_launchers(root)
    inventories = {package: native_inventory(root, package) for package in PACKAGES}
    examples = []
    for directory in MANIFESTS:
        path = root / f"crates/{PACKAGE}/examples/{directory}/manifest.json"
        if not path.is_file():
            raise ValueError(f"missing API example manifest: {path.relative_to(root)}")
        manifest = json.loads(path.read_text())
        result = validate(root, manifest, directory=directory, inventories=inventories)
        examples.extend(result["examples"])
    for key, label in (
        ("id", "example ID"),
        ("sourceFile", "program file"),
        ("targets", "native target"),
    ):
        seen = set()
        for example in examples:
            values = example[key] if key == "targets" else [example[key]]
            for value in values:
                if value in seen:
                    raise ValueError(f"duplicate {label}: {value}")
                seen.add(value)
    shipped = {
        path.relative_to(root).as_posix()
        for path in (root / f"crates/{PACKAGE}/examples").glob("api_*.rs")
    }
    if {example["sourceFile"] for example in examples} != shipped:
        raise ValueError("manifests and complete API program files disagree")
    return {
        "nativeInventories": [
            {"sourceFile": inventory["sourceFile"], "sha256": inventory["sha256"]}
            for inventory, _ in inventories.values()
        ],
        "examples": examples,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="write exact source payload and hashes")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    result = validate_workspace(root)
    if args.output:
        args.output.write_text(json.dumps(result, indent=2) + "\n")
    count = sum(len(item["targets"]) for item in result["examples"])
    print(f"validated {len(result['examples'])} complete Rust programs on {count} native targets")


if __name__ == "__main__":
    main()
