"""The example gate fails when its table drifts from the workspace, and reads its rows right."""

from __future__ import annotations

import json
import os
import socket
import subprocess
import sys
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
    assert run_examples.control_qualified(version) is qualified


def test_only_a_pane_example_is_handed_the_fixture_server(tmp_path: Path) -> None:
    fixture = run_examples.Fixture(tmp_path)
    fixture.tmux_value = "/s,1,0"
    pane, plain = run_examples.parse_table(
        "libtmux | inspect | | | | examples | pane\nlibtmux | scratch | | | | hello\n"
    )
    assert run_examples.run_environment(pane, fixture)["LIBTMUX_SANDBOX_TMUX"] == "/s,1,0"
    assert "LIBTMUX_SANDBOX_TMUX" not in run_examples.run_environment(plain, fixture)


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


def test_only_the_three_native_fixture_readers_need_copied_builds() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    readers = run_examples.native_reader_keys(rows)
    assert readers == {
        "libtmux-blocking|native_workflow",
        "libtmux|native_workflow",
        "libtmux|api_mixed",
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


@pytest.mark.parametrize("driven", [False, True])
def test_each_example_has_a_deadline(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capfd: pytest.CaptureFixture[str], driven: bool
) -> None:
    driver = "mcp_handshake" if driven else ""
    (row,) = run_examples.parse_table(f"crate | delayed | | | {driver} | |")
    fixture = run_examples.Fixture(tmp_path)
    script = "import time; print('{\"result\": {}}', flush=True); time.sleep(1)"
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 0.1, raising=False)
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: [sys.executable, "-c", script])
    run = run_examples.run_driven if driven else run_examples.run_plain
    assert not run(row, fixture, tmp_path / "out")
    assert "crate|delayed" in capfd.readouterr().err


def test_completed_process_is_owned_until_the_caller_reaps_it() -> None:
    with subprocess.Popen([sys.executable, "-c", "pass"], start_new_session=True) as child:
        assert run_examples.run_to_deadline(child)
        result = os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOWAIT)
        assert result is not None and result.si_pid == child.pid
    assert child.returncode == 0


def test_a_surviving_stdout_writer_does_not_extend_the_deadline(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    (row,) = run_examples.parse_table("crate | retained-pipe | | | | |")
    fixture = run_examples.Fixture(tmp_path)
    ready, release, finished = (tmp_path / name for name in ("ready", "release", "finished"))
    program = """
import os, sys, time
from pathlib import Path
if os.fork() == 0:
    os.setsid()
    ready, release, finished = map(Path, sys.argv[1:])
    ready.touch()
    end = time.monotonic() + 5
    while not release.exists() and time.monotonic() < end:
        time.sleep(.01)
    finished.touch()
    os._exit(0)
"""
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 0.5)
    args = [sys.executable, "-c", program, str(ready), str(release), str(finished)]
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: args)
    try:
        assert not run_examples.run_plain(row, fixture, tmp_path / "out")
        assert ready.exists()
        assert not finished.exists(), "the example waited for another process to close stdout"
    finally:
        release.touch()


def test_a_full_stdout_pipe_does_not_prevent_example_cleanup(tmp_path: Path) -> None:
    run_example = """
import sys
from pathlib import Path
import run_examples

(row,) = run_examples.parse_table('crate | full-pipe | | | | |')
directory = Path(sys.argv[1])
run_examples.EXAMPLE_SECONDS = 0.2
program = 'import time; print("hello", flush=True); time.sleep(1)'
run_examples.cargo_run = lambda *_: [sys.executable, '-c', program]
assert not run_examples.run_plain(row, run_examples.Fixture(directory), directory / 'out')
"""
    read_end, write_end = os.pipe()
    try:
        os.set_blocking(write_end, False)
        with pytest.raises(BlockingIOError):
            while True:
                os.write(write_end, b"x" * 4096)
        os.set_blocking(write_end, True)
        result = subprocess.run(
            [sys.executable, "-c", run_example, str(tmp_path)],
            cwd=Path(run_examples.__file__).parent,
            stdout=write_end,
            stderr=subprocess.PIPE,
            timeout=5,
            text=True,
            check=True,
        )
    finally:
        os.close(write_end)
        os.close(read_end)
    assert "crate|full-pipe exceeded" in result.stderr


def test_the_sandbox_inspection_uses_the_example_deadline(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capfd: pytest.CaptureFixture[str]
) -> None:
    cargo = tmp_path / "cargo"
    cargo.write_text("#!/bin/sh\nexec sleep 1\n")
    cargo.chmod(0o700)
    monkeypatch.setenv("PATH", f"{tmp_path}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 0.2)

    fixture = run_examples.Fixture(tmp_path)
    assert run_examples.sandbox_probe(fixture, tmp_path / "probe.out") == "sandbox/deadline"
    assert "sandbox/inspect exceeded" in capfd.readouterr().err


def test_example_group_can_clean_up_after_its_leader_exits(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    (row,) = run_examples.parse_table("crate | cleanup | | | | |")
    program = """
import os, signal, sys, time
from pathlib import Path

leader_exited, ready, cleaned = map(Path, sys.argv[1:])

def finish(_signal, _frame):
    end = time.monotonic() + 2
    while not leader_exited.exists() and time.monotonic() < end:
        time.sleep(.01)
    assert leader_exited.exists()
    time.sleep(.15)
    cleaned.touch()
    sys.exit(0)

def exit_leader(_signal, _frame):
    leader_exited.touch()
    sys.exit(0)

if os.fork() == 0:
    signal.signal(signal.SIGTERM, finish)
    ready.touch()
else:
    signal.signal(signal.SIGTERM, exit_leader)
time.sleep(5)
"""
    leader_exited, ready, cleaned = (tmp_path / name for name in ("exited", "ready", "cleaned"))
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 0.7)
    monkeypatch.setattr(run_examples, "TERMINATE_SECONDS", 0.7, raising=False)
    command = [sys.executable, "-c", program, str(leader_exited), str(ready), str(cleaned)]
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: command)

    assert not run_examples.run_plain(row, run_examples.Fixture(tmp_path), tmp_path / "out")
    assert ready.exists()
    assert cleaned.exists(), "the deadline cut off the group cleanup after its leader exited"
