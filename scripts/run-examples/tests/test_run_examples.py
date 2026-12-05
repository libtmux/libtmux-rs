"""The example gate fails when its table drifts from the workspace, and reads its rows right."""

from __future__ import annotations

import json
import socket
from pathlib import Path

import pytest
import run_examples


def test_a_row_is_seven_fields_and_a_short_row_is_padded() -> None:
    (row,) = run_examples.parse_table("libtmux | scratch | test-support | | | hello from tmux\n")
    assert (row.crate, row.example, row.features) == ("libtmux", "scratch", "test-support")
    assert (row.arguments, row.driver, row.expect, row.needs) == ("", "", "hello from tmux", "")


def test_comments_and_blank_lines_are_dropped() -> None:
    assert run_examples.parse_table("\n  # a note\n\n") == []


def test_the_needs_column_is_a_list_of_words() -> None:
    (row,) = run_examples.parse_table("libtmux | find | query | sh | | in window | pane control\n")
    assert row.arguments.split() == ["sh"]
    assert row.needs_word("pane")
    assert row.needs_word("control")
    assert not row.needs_word("pan")


def test_an_example_with_no_row_and_a_row_with_no_example_are_both_named() -> None:
    unlisted, missing = run_examples.compare(["a|renamed"], ["a|original", "b|new"])
    assert unlisted == ["a|original", "b|new"]
    assert missing == ["a|renamed"]


def test_the_table_names_every_example_the_workspace_ships() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    unlisted, missing = run_examples.compare(
        (row.key for row in rows), run_examples.workspace_examples()
    )
    assert (unlisted, missing) == ([], [])


@pytest.mark.parametrize(
    ("version", "qualified"),
    [
        ("3.6b", False),
        ("3.7-rc1", False),
        ("next-3.7", False),
        ("3.7", True),
        ("3.7b", True),
        ("3.8", True),
        ("next-3.9", True),
        ("garbage", False),
    ],
)
def test_control_examples_need_tmux_3_7_or_later(version: str, qualified: bool) -> None:
    assert run_examples.version_qualified(version, (3, 7)) is qualified


def test_the_standalone_owned_program_needs_tmux_3_8() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    program = next(row for row in rows if row.key == "libtmux|run_application")
    assert program.needs_word("tmux-3.8")
    assert program.needs_word("line")
    assert program.expect == "run: exit 7, last λ"
    assert not run_examples.version_qualified("3.7c", (3, 8))
    assert not run_examples.version_qualified("3.8-rc1", (3, 8))
    assert run_examples.version_qualified("3.8", (3, 8))


def test_only_a_pane_example_is_handed_the_fixture_server(tmp_path: Path) -> None:
    fixture = run_examples.Fixture(tmp_path)
    fixture.tmux_value = "/s,1,0"
    pane, plain = run_examples.parse_table(
        "libtmux | inspect | | | | examples | pane\nlibtmux | scratch | | | | hello\n"
    )
    assert run_examples.run_environment(pane, fixture)["LIBTMUX_SANDBOX_TMUX"] == "/s,1,0"
    assert "LIBTMUX_SANDBOX_TMUX" not in run_examples.run_environment(plain, fixture)


def test_portable_examples_get_the_runners_private_temp_dir(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("TMPDIR", "/ambient/tmp")
    fixture = run_examples.Fixture(tmp_path)
    (row,) = run_examples.parse_table("libtmux-tokio | api_input | | | | input\n")
    assert run_examples.run_environment(row, fixture)["TMPDIR"] == str(tmp_path / "tmp")


def test_example_leftovers_survive_the_cleanup_for_inspection(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir = tmp_path / "example-run"
    leftovers = run_dir / "tmp" / "unremoved"
    leftovers.mkdir(parents=True)
    fixture = run_examples.Fixture(run_dir)
    monkeypatch.setattr(fixture, "stop", lambda: None)
    with pytest.raises(RuntimeError, match="example left a socket or directory"):
        fixture.finish()
    assert leftovers.is_dir()


def test_launcher_lock_files_do_not_count_as_example_leftovers(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    run_dir = tmp_path / "example-run"
    fixture = run_examples.Fixture(run_dir)
    fixture.tempdir.mkdir(parents=True)
    (fixture.tempdir / "uv-fixture.lock").touch()
    monkeypatch.setattr(fixture, "stop", lambda: None)
    fixture.finish()
    assert not run_dir.exists()


def test_api_manifests_name_the_output_ci_requires() -> None:
    rows = {row.key: row for row in run_examples.parse_table(run_examples.TABLE)}
    for crate in ("libtmux", "libtmux-tokio"):
        manifest = run_examples.ROOT / "crates" / crate / "examples/api/manifest.json"
        for example in json.loads(manifest.read_text())["examples"]:
            key = f"{crate}|{example['cargoExample']}"
            assert rows[key].expect == example["expectedOutput"], key
            assert rows[key].needs_word("line"), key


def test_watch_requires_the_announced_window_name_on_a_complete_line() -> None:
    rows = {row.example: row for row in run_examples.parse_table(run_examples.TABLE)}
    watch = rows["watch"]
    assert watch.matches_output(f"ready\n{watch.expect}\n")
    assert not watch.matches_output(f"{watch.expect}-later\n")
    assert not watch.matches_output(f"previous {watch.expect}\n")
    assert rows["scratch"].matches_output("saved hello from tmux in the pane\n")


def test_a_cargo_example_command_names_its_crate_features_and_arguments(tmp_path: Path) -> None:
    (row,) = run_examples.parse_table("libtmux | find | query | sh | | in window | pane\n")
    command = run_examples.cargo_run(row, run_examples.Fixture(tmp_path))
    assert command[:3] == ["cargo", "run", "--quiet"]
    assert command[command.index("--manifest-path") + 1] == "crates/libtmux/Cargo.toml"
    assert command[command.index("--features") + 1] == "query"
    assert command[-2:] == ["--", "sh"]


def test_mixed_reader_receives_the_socket_as_a_single_argument(tmp_path: Path) -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    mixed = next(row for row in rows if row.key == "libtmux|api_mixed")
    fixture = run_examples.Fixture(tmp_path / "private directory")
    assert mixed.features.split(",") == ["blocking", "tokio"]
    fixture.examples[mixed.key] = tmp_path / "mixed"
    assert run_examples.cargo_run(mixed, fixture)[-2:] == [
        str(tmp_path / "mixed"),
        str(fixture.socket),
    ]


@pytest.mark.parametrize(
    "key", ["libtmux-blocking|native_workflow", "libtmux|native_workflow", "libtmux|api_mixed"]
)
def test_copied_workflows_run_as_ordinary_readers(tmp_path: Path, key: str) -> None:
    rows = {row.key: row for row in run_examples.parse_table(run_examples.TABLE)}
    fixture = run_examples.Fixture(tmp_path)
    fixture.examples = {key: tmp_path / "copied reader"}
    command = run_examples.cargo_run(rows[key], fixture)
    assert command[1].endswith("/scripts/sandbox/sandbox_runner.py")
    assert command[-2:] == [str(tmp_path / "copied reader"), str(fixture.socket)]
    assert "test-support" not in rows[key].features.split(",")


def test_build_output_selects_the_example_executable_not_a_dependency(tmp_path: Path) -> None:
    (row,) = run_examples.parse_table("libtmux | native_workflow | blocking,plan\n")
    binary = tmp_path / "target/debug/examples/native_workflow"
    output = "\n".join(
        json.dumps(record)
        for record in [
            {"reason": "compiler-artifact", "target": {"name": "libtmux", "kind": ["lib"]}},
            {
                "reason": "compiler-artifact",
                "target": {"name": "native_workflow", "kind": ["example"]},
                "executable": str(binary),
            },
            {"reason": "build-finished", "success": True},
        ]
    )
    assert run_examples.example_executable(output, row) == binary


def test_native_fixture_readers_use_copied_builds() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    readers = run_examples.native_reader_keys(rows)
    assert readers == {
        "libtmux-blocking|native_workflow",
        "libtmux|native_workflow",
        "libtmux|api_mixed",
        "libtmux|owned_program",
    }
    for row in rows:
        command = run_examples.cargo_build(row, readers)
        assert ("--message-format=json-render-diagnostics" in command) is (row.key in readers)


def test_fixture_and_teardown_use_the_selected_tmux_without_ambient_selectors(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    binary = tmp_path / "selected tmux"
    calls = tmp_path / "calls"
    binary.write_text(
        "#!/bin/sh\n"
        'test -z "${TMUX+x}${TMUX_PANE+x}${LIBTMUX_SOCKET+x}'
        '${LIBTMUX_SOCKET_PATH+x}${LIBTMUX_SOCKET_NAME+x}" || exit 70\n'
        f'echo "$@" >> "{calls}"\n'
    )
    binary.chmod(0o700)
    monkeypatch.setenv("LIBTMUX_TEST_TMUX", str(binary))
    for name in (
        "TMUX",
        "TMUX_PANE",
        "LIBTMUX_SOCKET",
        "LIBTMUX_SOCKET_PATH",
        "LIBTMUX_SOCKET_NAME",
    ):
        monkeypatch.setenv(name, "ambient")
    fixture = run_examples.Fixture(tmp_path)
    fixture.tmux("-V")
    fixture.stop()
    assert [line.split()[-1] for line in calls.read_text().splitlines()] == ["-V", "kill-server"]


def test_failed_stop_preserves_the_socket_for_inspection(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("LIBTMUX_TEST_TMUX", "/bin/false")
    fixture = run_examples.Fixture(tmp_path)
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(fixture.socket))
        listener.listen()
        with pytest.raises(RuntimeError, match="retained"):
            fixture.stop()
        assert fixture.socket.is_socket()
