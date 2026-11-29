"""Construction checks for the example forms published by this workspace.

This is a lint, not Rust or shell name resolution. The compiler and reader
runs without test-support check whether the displayed program is sufficient.
"""

from __future__ import annotations

import re
import sys
import tomllib
from collections.abc import Callable, Iterable
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "check-doc-blocks"))
from check_doc_blocks import RUST_NON_CODE, attribute_ends

Reader = Callable[[Path], Iterable[tuple[int, str, str]]]
NOT_RUST = {"console", "text", "toml", "yaml", "json", "sh", "bash", "diff", "md"}
FIXTURE_FILES = {
    "crates/libtmux-blocking/src/test.rs",
    "crates/libtmux-tokio/src/test.rs",
    "crates/libtmux-tokio/examples/sweep.rs",
}
FIXTURE_SECTIONS = {
    "crates/libtmux/README.md": {"Isolate a native test"},
    "crates/libtmux-blocking/README.md": {"Isolate a native test"},
    "crates/libtmux-tokio/README.md": {"[`TestServer`]: a private tmux per test"},
}
INCLUDED = re.compile(r'include_str!\("([^\"]+)"\)')
REFERENCE = re.compile(
    r"\bTestServer\w*\b"
    r"|\blibtmux(?:_tokio|_blocking)?\s*::\s*(?:(?:blocking|tokio)\s*::\s*)?test\b"
    r"|\btest\s*::\s*(?:unique_name|retry_until|scaled|install_executable|reap_abandoned_servers)\b"
)
FEATURE = re.compile(r'\bcfg(?:_attr)?\s*\(\s*feature\s*=\s*"test-support"')
CARGO_FEATURE = re.compile(
    r'\b(?:required-)?features\s*=\s*\[[^\]]*"(?:[^"/]*/)?test-support"', re.DOTALL
)
CARGO_COMMAND = re.compile(
    r"(?m)^\s*(?:\$\s+)?cargo\s+(?:run|build)\b[^\n]*(?:reader_fixture|(?:--features|-F)[^\n]*test-support)"
)


def rust_fixture_use(code: str) -> bool:
    """Lint code and hidden setup while ignoring prose, comments and string data."""
    code = RUST_NON_CODE.sub(
        lambda match: '"test-support"' if match[0] == '"test-support"' else " ", code
    )
    return bool(REFERENCE.search(code) or FEATURE.search(code))


def doc_includes(path: Path) -> list[Path]:
    """Reuse the attribute scanner so a const include does not count as rustdoc."""
    lines = path.read_text().splitlines()
    found = []
    previous = 0
    for end, is_doc in attribute_ends(lines).items():
        start = next(
            index
            for index in range(previous, end + 1)
            if lines[index].strip().startswith(("#[", "#!["))
        )
        previous = end + 1
        if is_doc:
            found.extend(
                (path.parent / match[1]).resolve()
                for match in INCLUDED.finditer("\n".join(lines[start : end + 1]))
            )
    return found


def sections(text: str, line: int) -> tuple[str, ...]:
    """Return the Markdown heading scope before a fence."""
    found: list[tuple[int, str]] = []
    for heading in re.finditer(
        r"(?m)^(#{1,6})\s+(.+?)\s*$", "\n".join(text.splitlines()[: line - 1])
    ):
        found = [(level, title) for level, title in found if level < len(heading[1])]
        found.append((len(heading[1]), heading[2]))
    return tuple(title for _, title in found)


def fixture_violations(root: Path, rust_reader: Reader, markdown_reader: Reader) -> list[str]:
    """Check displayed fences, shipped programs and their Cargo construction."""
    errors = []
    crates = root / "crates"

    def fail(path: Path, line: int, detail: str = "") -> None:
        errors.append(f"{path}:{line}: ordinary example requires fixture support{detail}")

    def exempt(path: Path) -> bool:
        return path.relative_to(root).as_posix() in FIXTURE_FILES

    programs = set(crates.glob("*/examples/**/*.rs"))
    for manifest in crates.glob("*/Cargo.toml"):
        for example in tomllib.loads(manifest.read_text()).get("example", []):
            path = manifest.parent / example.get("path", f"examples/{example['name']}.rs")
            programs.add(path)
            if not exempt(path) and "test-support" in example.get("required-features", []):
                fail(manifest, 1, f" (example {example['name']} required-features)")
    for path in sorted(programs):
        if path.is_file() and not exempt(path) and rust_fixture_use(path.read_text()):
            fail(path, 1)
    for path in sorted(crates.rglob("*.rs")):
        if exempt(path) or any(
            part in {"tests", "benches", "target"} for part in path.relative_to(crates).parts
        ):
            continue
        for line, language, body in rust_reader(path):
            if language.split(",", 1)[0] not in NOT_RUST and rust_fixture_use(body):
                fail(path, line)
        for target in doc_includes(path):
            if target.suffix == ".rs" and target.is_file() and rust_fixture_use(target.read_text()):
                fail(path, 1, f" (included source {target})")
    pages = [*crates.rglob("*.md")]
    if (root / "README.md").is_file():
        pages.append(root / "README.md")
    for path in sorted(pages):
        if any(part in {"tests", "benches", "target"} for part in path.relative_to(root).parts):
            continue
        text = path.read_text()
        allowed = FIXTURE_SECTIONS.get(path.relative_to(root).as_posix(), set())
        for line, language, body in markdown_reader(path):
            scope = sections(text, line)
            if allowed.intersection(scope):
                continue
            language = language.split(",", 1)[0]
            if language not in NOT_RUST:
                bad = rust_fixture_use(body)
            elif language == "toml":
                bad = bool(CARGO_FEATURE.search(body))
            else:
                bad = language in {"sh", "bash", "console"} and bool(CARGO_COMMAND.search(body))
            if bad:
                fail(path, line, f" ({' / '.join(scope)})" if scope else "")
    for path in crates.glob("*/examples/**/*.toml"):
        if CARGO_FEATURE.search(path.read_text()):
            fail(path, 1, " (consumer setup)")
    return sorted(set(errors))


def unwired_readmes(root: Path, markdown_reader: Reader) -> list[Path]:
    """Every repository or package README with Rust needs a real doc include."""
    candidates = [root / "README.md", *sorted((root / "crates").glob("*/README.md"))]
    included = {
        target
        for source_root in (root / "crates", root / "tools")
        for source in source_root.rglob("*.rs")
        if "target" not in source.parts
        for target in doc_includes(source)
    }
    return [
        page
        for page in candidates
        if page.is_file()
        and page.resolve() not in included
        and any(
            language.split(",", 1)[0] not in NOT_RUST for _, language, _ in markdown_reader(page)
        )
    ]
