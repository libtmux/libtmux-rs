#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Hold recorded quality numbers at their bars.

`ratchets.toml` at the repository root names each number, how to measure it,
which way is better and the value it must not get worse than. A check fails
when a number is worse than its bar. It also fails when a number is better,
because the bar then no longer holds the tree at what it has reached: run
`--tighten` and commit the new bar with the change that earned it.

Run from the repository root:

    uv run scripts/ratchet/ratchet.py
    uv run scripts/ratchet/ratchet.py --tighten
    uv run scripts/ratchet/ratchet.py --only readme-longest-rust-block

A ratchet marked `on-request = true` needs a tool or a long build, so it is
measured only when `--only` names it.
"""

from __future__ import annotations

import argparse
import dataclasses
import pathlib
import re
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
MEASURES = ("lines-matching", "longest-fence", "longest-file", "command")
DIRECTIONS = ("down", "up")


class ConfigError(Exception):
    """A ratchet table that cannot be measured as written."""


@dataclasses.dataclass(frozen=True)
class Ratchet:
    """One recorded number and how to measure it."""

    name: str
    measure: str
    direction: str
    bar: int
    goal: int
    paths: tuple[str, ...] = ()
    exclude: tuple[str, ...] = ()
    pattern: str = ""
    language: str = "rust"
    command: tuple[str, ...] = ()
    on_request: bool = False


@dataclasses.dataclass(frozen=True)
class Reading:
    """A measured value compared with its bar."""

    ratchet: Ratchet
    value: int

    @property
    def verdict(self) -> str:
        """Say whether the value is worse than, better than or at the bar.

        >>> down = Ratchet("n", "command", "down", bar=8, goal=0)
        >>> [Reading(down, value).verdict for value in (9, 8, 7)]
        ['worse', 'held', 'better']
        >>> up = Ratchet("n", "command", "up", bar=8, goal=10)
        >>> [Reading(up, value).verdict for value in (9, 8, 7)]
        ['better', 'held', 'worse']
        """
        if self.value == self.ratchet.bar:
            return "held"
        lower = self.value < self.ratchet.bar
        return "better" if lower == (self.ratchet.direction == "down") else "worse"


def load(text: str) -> list[Ratchet]:
    """Read every `[ratchet.<name>]` table, refusing one that names no measure."""
    tables = tomllib.loads(text).get("ratchet", {})
    ratchets = []
    for name, table in tables.items():
        measure = table.get("measure")
        direction = table.get("direction")
        if measure not in MEASURES:
            raise ConfigError(f"{name}: measure must be one of {', '.join(MEASURES)}")
        if direction not in DIRECTIONS:
            raise ConfigError(f"{name}: direction must be down or up")
        for key in ("bar", "goal"):
            value = table.get(key)
            if not isinstance(value, int) or isinstance(value, bool):
                raise ConfigError(f"{name}: {key} must be an integer")
        if measure == "command" and not table.get("command"):
            raise ConfigError(f"{name}: a command measure needs a command")
        if measure != "command" and not table.get("paths"):
            raise ConfigError(f"{name}: a {measure} measure needs paths")
        if measure == "lines-matching" and not table.get("pattern"):
            raise ConfigError(f"{name}: a lines-matching measure needs a pattern")
        ratchets.append(
            Ratchet(
                name=name,
                measure=measure,
                direction=direction,
                bar=table["bar"],
                goal=table["goal"],
                paths=tuple(table.get("paths", ())),
                exclude=tuple(table.get("exclude", ())),
                pattern=table.get("pattern", ""),
                language=table.get("language", "rust"),
                command=tuple(table.get("command", ())),
                on_request=table.get("on-request", False) is True,
            )
        )
    return ratchets


def files(root: pathlib.Path, ratchet: Ratchet) -> list[pathlib.Path]:
    """Expand the ratchet's globs, dropping excluded paths.

    A glob that matches nothing is refused: a moved file would otherwise read
    as a count of zero, which is the best value a `down` ratchet can have.
    """
    found: set[pathlib.Path] = set()
    for glob in ratchet.paths:
        matched = [path for path in root.glob(glob) if path.is_file()]
        if not matched:
            raise ConfigError(f"{ratchet.name}: {glob} matches no file")
        found.update(matched)
    excluded = {path for glob in ratchet.exclude for path in root.glob(glob)}
    return sorted(found - excluded)


def lines_matching(paths: list[pathlib.Path], pattern: str) -> int:
    """Count the lines the pattern is found in."""
    regex = re.compile(pattern)
    return sum(
        1
        for path in paths
        for line in path.read_text(encoding="utf-8").splitlines()
        if regex.search(line)
    )


def longest_fence(paths: list[pathlib.Path], language: str) -> int:
    """Return the line count of the longest fenced block in `language`."""
    longest = 0
    for path in paths:
        opening = ""
        counted = False
        length = 0
        for line in path.read_text(encoding="utf-8").splitlines():
            match = FENCE.match(line)
            if match and not opening:
                opening = match.group(1)
                info = match.group(2).strip().split(",")[0]
                counted = info == language
                length = 0
            elif match and match.group(1).startswith(opening) and not match.group(2).strip():
                if counted:
                    longest = max(longest, length)
                opening = ""
            elif opening:
                length += 1
    return longest


def longest_file(paths: list[pathlib.Path]) -> int:
    """Return the line count of the longest file."""
    return max(len(path.read_text(encoding="utf-8").splitlines()) for path in paths)


def run_command(root: pathlib.Path, ratchet: Ratchet) -> int:
    """Run the command and read the last integer on its standard output.

    With a `pattern`, the reading is the last match of its one group, so a
    command that prints a table can name the cell.
    """
    result = subprocess.run(
        list(ratchet.command), cwd=root, capture_output=True, text=True, check=False
    )
    if result.returncode != 0:
        raise ConfigError(
            f"{ratchet.name}: command exited {result.returncode}: {result.stderr.strip()}"
        )
    numbers = re.findall(ratchet.pattern or r"-?\d+", result.stdout, re.MULTILINE)
    if not numbers:
        raise ConfigError(f"{ratchet.name}: command printed no integer")
    return int(numbers[-1])


def measure(root: pathlib.Path, ratchet: Ratchet) -> int:
    """Take the ratchet's reading from the tree at `root`."""
    if ratchet.measure == "command":
        return run_command(root, ratchet)
    paths = files(root, ratchet)
    if not paths:
        raise ConfigError(f"{ratchet.name}: every matched file is excluded")
    if ratchet.measure == "lines-matching":
        return lines_matching(paths, ratchet.pattern)
    if ratchet.measure == "longest-fence":
        return longest_fence(paths, ratchet.language)
    return longest_file(paths)


def tighten(text: str, readings: list[Reading]) -> str:
    """Rewrite the bar of each ratchet that beat it, leaving the rest of the file alone."""
    for reading in readings:
        if reading.verdict != "better":
            continue
        table = re.compile(
            rf"(^\[ratchet\.{re.escape(reading.ratchet.name)}\]\n(?:(?!^\[).*\n)*?^bar = )-?\d+",
            re.MULTILINE,
        )
        text, count = table.subn(rf"\g<1>{reading.value}", text)
        if count != 1:
            raise ConfigError(f"{reading.ratchet.name}: no bar line to rewrite")
    return text


def report(reading: Reading) -> str:
    """Describe one reading on one line."""
    ratchet = reading.ratchet
    line = f"{reading.verdict:<6} {ratchet.name}: {reading.value} (bar {ratchet.bar}, goal {ratchet.goal})"
    if reading.verdict == "worse":
        line += f"; {ratchet.direction} is better"
    if reading.verdict == "better":
        line += "; record it with --tighten"
    return line


def main(argv: list[str] | None = None) -> int:
    """Check every ratchet, or rewrite the bars that were beaten."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--config", type=pathlib.Path, default=ROOT / "ratchets.toml")
    parser.add_argument("--root", type=pathlib.Path, default=ROOT)
    parser.add_argument("--only", action="append", default=[], metavar="NAME")
    parser.add_argument("--tighten", action="store_true", help="rewrite beaten bars")
    arguments = parser.parse_args(argv)

    text = arguments.config.read_text(encoding="utf-8")
    try:
        ratchets = load(text)
        unknown = set(arguments.only) - {ratchet.name for ratchet in ratchets}
        if unknown:
            raise ConfigError(f"no ratchet named {', '.join(sorted(unknown))}")
        selected = [
            ratchet
            for ratchet in ratchets
            if ratchet.name in arguments.only or not (arguments.only or ratchet.on_request)
        ]
        readings = [Reading(ratchet, measure(arguments.root, ratchet)) for ratchet in selected]
        if arguments.tighten:
            arguments.config.write_text(tighten(text, readings), encoding="utf-8")
    except ConfigError as error:
        print(f"ratchet: {error}", file=sys.stderr)
        return 2

    for reading in readings:
        print(report(reading))
    worse = [reading for reading in readings if reading.verdict == "worse"]
    better = [reading for reading in readings if reading.verdict == "better"]
    if worse:
        print(f"ratchet: {len(worse)} of {len(readings)} got worse", file=sys.stderr)
        return 1
    if better and not arguments.tighten:
        print(f"ratchet: {len(better)} beat the bar and are not recorded", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
