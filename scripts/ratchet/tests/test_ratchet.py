"""Break a tree one way at a time and check the ratchet notices."""

from __future__ import annotations

import pathlib

import pytest
import ratchet

CONFIG = """\
# Kept by --tighten.
[ratchet.byte-compares]
measure = "lines-matching"
pattern = 'as_bytes\\(\\) == b"'
paths = ["docs/*.md"]
direction = "down"
bar = 2
goal = 0

[ratchet.longest-block]
measure = "longest-fence"
paths = ["README.md"]
direction = "down"
bar = 3
goal = 2
"""

README = """\
# Title

```rust
one();
two();
three();
```

```console
$ a
$ b
$ c
$ d
```
"""

GUIDE = """\
assert!(line.as_bytes() == b"42");
assert!(other.as_bytes() == b"43");
assert!(line == "42");
"""


@pytest.fixture
def tree(tmp_path: pathlib.Path) -> pathlib.Path:
    (tmp_path / "ratchets.toml").write_text(CONFIG, encoding="utf-8")
    (tmp_path / "README.md").write_text(README, encoding="utf-8")
    (tmp_path / "docs").mkdir()
    (tmp_path / "docs" / "guide.md").write_text(GUIDE, encoding="utf-8")
    return tmp_path


def run(tree: pathlib.Path, *extra: str) -> int:
    return ratchet.main(["--config", str(tree / "ratchets.toml"), "--root", str(tree), *extra])


def test_a_tree_at_its_bars_passes(tree: pathlib.Path) -> None:
    assert run(tree) == 0


def test_one_more_match_than_the_bar_fails(
    tree: pathlib.Path, capsys: pytest.CaptureFixture[str]
) -> None:
    guide = tree / "docs" / "guide.md"
    guide.write_text(GUIDE + 'assert!(third.as_bytes() == b"44");\n', encoding="utf-8")

    assert run(tree) == 1
    assert "worse  byte-compares: 3 (bar 2, goal 0)" in capsys.readouterr().out


def test_a_longer_block_than_the_bar_fails(tree: pathlib.Path) -> None:
    readme = tree / "README.md"
    readme.write_text(README.replace("three();", "three();\nfour();"), encoding="utf-8")

    assert run(tree) == 1


def test_a_fence_in_another_language_is_not_measured(tree: pathlib.Path) -> None:
    paths = [tree / "README.md"]

    assert ratchet.longest_fence(paths, "rust") == 3
    assert ratchet.longest_fence(paths, "console") == 4


def test_beating_the_bar_fails_until_it_is_recorded(
    tree: pathlib.Path, capsys: pytest.CaptureFixture[str]
) -> None:
    guide = tree / "docs" / "guide.md"
    guide.write_text('assert!(line == "42");\n', encoding="utf-8")

    assert run(tree) == 1
    assert "record it with --tighten" in capsys.readouterr().out

    assert run(tree, "--tighten") == 0
    recorded = (tree / "ratchets.toml").read_text(encoding="utf-8")
    assert recorded == CONFIG.replace("bar = 2", "bar = 0")
    assert run(tree) == 0


def test_tighten_never_loosens_a_bar(tree: pathlib.Path) -> None:
    guide = tree / "docs" / "guide.md"
    guide.write_text(GUIDE + 'assert!(third.as_bytes() == b"44");\n', encoding="utf-8")

    assert run(tree, "--tighten") == 1
    assert (tree / "ratchets.toml").read_text(encoding="utf-8") == CONFIG


def test_a_glob_matching_nothing_is_refused(
    tree: pathlib.Path, capsys: pytest.CaptureFixture[str]
) -> None:
    (tree / "docs" / "guide.md").rename(tree / "guide.md")

    assert run(tree) == 2
    assert "docs/*.md matches no file" in capsys.readouterr().err


def test_only_checks_the_named_ratchet(tree: pathlib.Path) -> None:
    guide = tree / "docs" / "guide.md"
    guide.write_text(GUIDE + 'assert!(third.as_bytes() == b"44");\n', encoding="utf-8")

    assert run(tree, "--only", "longest-block") == 0
    assert run(tree, "--only", "missing") == 2


def test_longest_file_ignores_excluded_paths(tmp_path: pathlib.Path) -> None:
    (tmp_path / "src").mkdir()
    (tmp_path / "src" / "lib.rs").write_text("a\nb\n", encoding="utf-8")
    (tmp_path / "src" / "tests.rs").write_text("a\nb\nc\nd\n", encoding="utf-8")
    config = ratchet.Ratchet(
        "longest", "longest-file", "down", 2, 2, paths=("src/*.rs",), exclude=("src/tests.rs",)
    )

    assert ratchet.measure(tmp_path, config) == 2


def test_a_command_reports_its_last_integer(tmp_path: pathlib.Path) -> None:
    config = ratchet.Ratchet(
        "covered", "command", "up", 90, 95, command=("printf", "lines 1200 covered 91")
    )

    assert ratchet.measure(tmp_path, config) == 91
    assert ratchet.Reading(config, 91).verdict == "better"


def test_a_failing_command_is_not_a_reading(tmp_path: pathlib.Path) -> None:
    config = ratchet.Ratchet("covered", "command", "up", 90, 95, command=("false",))

    with pytest.raises(ratchet.ConfigError, match="command exited 1"):
        ratchet.measure(tmp_path, config)


@pytest.mark.parametrize(
    ("table", "message"),
    [
        ('measure = "guess"\ndirection = "down"\nbar = 1\ngoal = 0', "measure must be one of"),
        ('measure = "command"\ndirection = "left"\nbar = 1\ngoal = 0', "direction must be"),
        ('measure = "command"\ndirection = "down"\nbar = "1"\ngoal = 0', "bar must be an integer"),
        ('measure = "command"\ndirection = "down"\nbar = 1\ngoal = 0', "needs a command"),
        ('measure = "longest-file"\ndirection = "down"\nbar = 1\ngoal = 0', "needs paths"),
        (
            'measure = "lines-matching"\npaths = ["a"]\ndirection = "down"\nbar = 1\ngoal = 0',
            "needs a pattern",
        ),
    ],
)
def test_an_unmeasurable_table_is_refused(table: str, message: str) -> None:
    with pytest.raises(ratchet.ConfigError, match=message):
        ratchet.load(f"[ratchet.broken]\n{table}\n")


def test_a_command_pattern_names_the_cell(tmp_path: pathlib.Path) -> None:
    table = "file.rs 10 2 80.00%\nTOTAL 200 50 75.49%\n"
    config = ratchet.Ratchet(
        "covered",
        "command",
        "up",
        75,
        85,
        pattern=r"^TOTAL \d+ \d+ (\d+)",
        command=("printf", "%s", table),
    )

    assert ratchet.measure(tmp_path, config) == 75


def test_an_on_request_ratchet_runs_only_when_named(
    tree: pathlib.Path, capsys: pytest.CaptureFixture[str]
) -> None:
    config = tree / "ratchets.toml"
    config.write_text(
        CONFIG
        + """
[ratchet.covered]
measure = "command"
command = ["printf", "74"]
direction = "up"
bar = 75
goal = 85
on-request = true
""",
        encoding="utf-8",
    )

    assert run(tree) == 0
    assert "covered" not in capsys.readouterr().out
    assert run(tree, "--only", "covered") == 1
    assert "worse  covered: 74 (bar 75, goal 85)" in capsys.readouterr().out


@pytest.mark.parametrize("field", ["bar", "goal"])
def test_boolean_bar_or_goal_is_rejected(field: str) -> None:
    text = CONFIG.replace(f"{field} = 2", f"{field} = true").replace(
        f"{field} = 0", f"{field} = false"
    )
    with pytest.raises(ratchet.ConfigError, match=f"{field} must be an integer"):
        ratchet.load(text)
