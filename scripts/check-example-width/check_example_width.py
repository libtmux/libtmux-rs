#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Check the width of code that readers see in this repository."""

from __future__ import annotations

import itertools
import re
import subprocess
import sys
import tomllib
import unicodedata
from collections.abc import Iterable, Iterator
from pathlib import Path

WIDTH = 80
CONFIG = Path(".github/example-width.toml")
FENCE = re.compile(r"^\s*(?P<mark>`{3,}|~{3,})\s*(?P<info>[^`\s].*?)?\s*$")
LINE_DOC = re.compile(r"(?m)^\s*//(?:/(?!/)|!) ?(?P<body>[^\n]*)$")
RAW_DOC = re.compile(r'\bdoc\s*=\s*r(?P<hashes>\#*)"(?P<body>.*?)"(?P=hashes)', re.DOTALL)
LIST_ITEM = re.compile(r"^\s*(?:[-+*]|\d+[.)])[ \t]+")
RUST = {"rust", "no_run", "ignore", "compile_fail", "should_panic", "edition2024"}
CONSOLES = {"console", "shell-session", "pycon"}
PROMPTS = ("$ ", "PS> ", ">>> ", "... ")
URL = re.compile(r"(?:(?:\#|//[!/]?|-|\*|>)\s*)?<?[a-z][a-z0-9+.-]*://[^\s>]+>?$")


def columns(text: str) -> int:
    """Measure display columns using four-column tab stops."""
    count = 0
    for char in text:
        if char == "\t":
            count += 4 - count % 4
        elif not unicodedata.combining(char):
            count += 2 if unicodedata.east_asian_width(char) in {"W", "F"} else 1
    return count


def visible(body: list[tuple[int, str]], language: str) -> Iterator[tuple[int, str]]:
    first = next((line.lstrip() for _, line in body if line.strip()), "")
    if language == "text" and not first.startswith(PROMPTS):
        return
    if language in CONSOLES | {"text"} and any(
        line.lstrip().startswith(PROMPTS) for _, line in body
    ):
        continuation = False
        notes = []
        for number, line in body:
            code = line.lstrip()
            if continuation or code.startswith(PROMPTS):
                yield from notes
                notes.clear()
                yield number, line
                continuation = code.rstrip().endswith(("\\", "`", "|", "&&", "||"))
            elif code.startswith("# "):
                notes.append((number, line))
            else:
                notes.clear()
        return
    for number, line in body:
        if language in RUST and (line.strip() == "#" or line.lstrip().startswith("# ")):
            continue
        yield number, line


def code_lines(
    lines: Iterable[tuple[int, str]], *, rustdoc: bool = False
) -> Iterator[tuple[int, str]]:
    fence = language = ""
    body: list[tuple[int, str]] = []
    after_break = True
    indented = pre = False
    list_content = 0
    for number, line in lines:
        marker = FENCE.fullmatch(line)
        if fence:
            if marker and marker["mark"].startswith(fence) and not marker["info"]:
                yield from visible(body, language)
                fence = ""
                body.clear()
                after_break = True
            else:
                body.append((number, line))
            continue
        if marker:
            fence = marker["mark"]
            info = (marker["info"] or "").lower().split()
            if info and info[0] in {"{code-block}", "{code}", "{sourcecode}", "{code-cell}"}:
                info = info[1:]
            language = info[0].split(",", 1)[0] if info else "rust" if rustdoc else ""
            indented = False
            continue
        stripped = line.lstrip()
        if pre or stripped.startswith("<pre>"):
            pre = "</pre>" not in stripped
            yield number, line
        elif not stripped:
            after_break = True
        elif item := LIST_ITEM.match(line):
            list_content = columns(item[0])
            after_break = indented = False
        elif (after_break or indented) and columns(
            line[: len(line) - len(stripped)]
        ) >= 4 + list_content:
            if not rustdoc or not (stripped.startswith("# ") or stripped == "#"):
                yield number, line
            indented = True
        else:
            if columns(line[: len(line) - len(stripped)]) < list_content:
                list_content = 0
            after_break = stripped.startswith("#")
            indented = False
    if fence:
        yield from visible(body, language)


def markdown_lines(source: str) -> Iterator[tuple[int, str]]:
    yield from code_lines(enumerate(source.splitlines(), 1))


def rustdoc_lines(source: str) -> Iterator[tuple[int, str]]:
    lines = source.splitlines()
    comments = (
        (number, match["body"])
        for number, line in enumerate(lines, 1)
        if (match := LINE_DOC.fullmatch(line)) is not None
    )
    for _, block in itertools.groupby(
        enumerate(comments), key=lambda entry: entry[1][0] - entry[0]
    ):
        for number, _ in code_lines((line for _, line in block), rustdoc=True):
            yield number, lines[number - 1]
    for match in RAW_DOC.finditer(source):
        start = source.count("\n", 0, match.start("body")) + 1
        yield from code_lines(enumerate(match["body"].splitlines(), start), rustdoc=True)


def example_directory(path: Path) -> Path | None:
    if (
        len(path.parts) >= 4
        and path.parts[0] in {"crates", "tools"}
        and path.parts[2] == "examples"
    ):
        return Path(*path.parts[:3])
    return None


def formatter_problems(root: Path, files: Iterable[Path]) -> list[str]:
    expected = tomllib.loads((root / "rustfmt.toml").read_text()) | {"max_width": WIDTH}
    directories = {
        directory for path in files if (directory := example_directory(path)) is not None
    }
    problems = []
    for directory in sorted(directories):
        path = directory / "rustfmt.toml"
        try:
            actual = tomllib.loads((root / path).read_text())
        except (OSError, tomllib.TOMLDecodeError) as error:
            problems.append(f"{path}: {error}")
            continue
        if actual != expected:
            problems.append(f"{path}: copy root rustfmt.toml and set max_width = {WIDTH}")
    return problems


def check_files(
    root: Path, files: Iterable[Path], exclude: set[Path], allow: set[tuple[Path, str]]
) -> list[str]:
    problems = []
    seen: set[tuple[Path, str]] = set()
    selected = set(files)
    for path in sorted(selected - exclude):
        if path.suffix == ".md":
            candidates = markdown_lines((root / path).read_text())
        elif example_directory(path) is not None:
            if path.name == "rustfmt.toml":
                continue
            if path.suffix not in {".rs", ".toml"}:
                problems.append(f"{path}: example file needs an exclusion with a reason")
                continue
            candidates = enumerate((root / path).read_text().splitlines(), 1)
        elif path.suffix == ".rs":
            candidates = rustdoc_lines((root / path).read_text())
        else:
            continue
        for number, line in candidates:
            line = line.rstrip()
            width = columns(line)
            if width <= WIDTH or URL.fullmatch(LINE_DOC.sub(r"\g<body>", line).strip()):
                continue
            if (path, line) in allow:
                seen.add((path, line))
            else:
                problems.append(f"{path}:{number}: {width} columns, limit {WIDTH}")
    problems.extend(f"{path}: unused width allowance" for path, _ in sorted(allow - seen))
    problems.extend(f"{path}: unused width exclusion" for path in sorted(exclude - selected))
    return problems


def exceptions(root: Path) -> tuple[set[Path], set[tuple[Path, str]]]:
    config = tomllib.loads((root / CONFIG).read_text())
    if config.keys() - {"exclude", "allow"}:
        raise ValueError("use [[exclude]] or [[allow]]")
    exclude: set[Path] = set()
    allow: set[tuple[Path, str]] = set()
    for kind, records in config.items():
        if not isinstance(records, list):
            raise TypeError(f"use [[{kind}]] entries")
        fields = {"path", "reason", "line"} if kind == "allow" else {"path", "reason"}
        for entry in records:
            if (
                not isinstance(entry, dict)
                or entry.keys() != fields
                or not all(isinstance(value, str) and value.strip() for value in entry.values())
            ):
                required = ", ".join(sorted(fields))
                raise ValueError(f"[[{kind}]] requires {required}")
            path = Path(entry["path"])
            if kind == "allow":
                key = (path, entry["line"])
                if key in allow:
                    raise ValueError(f"{path}: duplicate width allowance")
                allow.add(key)
            else:
                if path in exclude:
                    raise ValueError(f"{path}: duplicate width exclusion")
                exclude.add(path)
    return exclude, allow


def main(root: Path) -> int:
    output = subprocess.run(
        [
            "git",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.md",
            ":(glob)crates/*/examples/**",
            ":(glob)tools/*/examples/**",
            ":(glob)crates/*/src/**/*.rs",
            ":(glob)tools/*/src/**/*.rs",
        ],
        cwd=root,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    ).stdout
    files = {
        Path(name)
        for name in output.split("\0")
        if name and (root / name).is_file() and not (root / name).is_symlink()
    }
    try:
        exclude, allow = exceptions(root)
        problems = formatter_problems(root, files) + check_files(root, files, exclude, allow)
    except (OSError, TypeError, ValueError) as error:
        print(f"{CONFIG}: {error}", file=sys.stderr)
        return 1
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        return 1
    print(f"Examples fit within {WIDTH} columns")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(Path(__file__).resolve().parents[2]))
