"""The example gate fails when its table drifts from the workspace, and reads its rows right."""

from __future__ import annotations

import fcntl
import json
import socket
import sys
from pathlib import Path

import pytest
import run_examples


@pytest.mark.parametrize("mode", ["quiet", "closed", "driven", "inherited"])
def test_an_example_must_finish_before_the_deadline(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], mode: str
) -> None:
    """The deadline covers stdout, child exit and a descendant holding the pipe."""
    row = next(
        row
        for row in run_examples.parse_table(run_examples.TABLE)
        if bool(row.driver) == (mode == "driven") and not row.needs and not row.arena_artifact
    )
    held = tmp_path / "held"
    slow = f"""
import fcntl, os, signal, time
handle = open({str(held)!r}, "w")
fcntl.flock(handle, fcntl.LOCK_EX)
signal.signal(signal.SIGTERM, signal.SIG_IGN)
print("ready", flush=True)
if {mode!r} == "closed":
    os.close(1)
time.sleep(4)
"""
    if mode == "inherited":
        program = f"import subprocess, sys; subprocess.Popen([sys.executable, '-c', {slow!r}])"
    elif mode == "driven":
        program = (
            """
import sys
assert 'initialize' in sys.stdin.readline()
print('{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{}}}', flush=True)
assert not sys.stdin.read()
"""
            + slow
        )
    else:
        program = slow
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 1.5)
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: [sys.executable, "-c", program])
    out = tmp_path / "out"
    launch = run_examples.run_driven if row.driver else run_examples.run_plain
    assert not launch(row, run_examples.Fixture(tmp_path), out)
    assert "ready" in out.read_text()
    error = capsys.readouterr().err
    assert row.example in error and "timed out" in error
    with held.open() as handle:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)


def test_a_pipe_outside_the_process_group_does_not_stop_the_suite(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    row = next(
        row
        for row in run_examples.parse_table(run_examples.TABLE)
        if not row.driver and not row.needs and not row.arena_artifact
    )
    # The writer leaves the group. It exits when the runner closes the read end.
    holder = """
import select
watch = select.poll()
watch.register(1, select.POLLERR)
print("holding stdout", flush=True)
watch.poll(12000)
"""
    program = (
        "import subprocess, sys; "
        f"subprocess.Popen([sys.executable, '-c', {holder!r}], start_new_session=True)"
    )
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 1.5)
    monkeypatch.setattr(run_examples, "STOP_GRACE", 0.1)
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: [sys.executable, "-c", program])
    fixture = run_examples.Fixture(tmp_path)
    out = tmp_path / "out"
    assert not run_examples.run_plain(row, fixture, out)
    assert "holding stdout" in out.read_text()
    assert "timed out" in capsys.readouterr().err
    program = "print('next example')"
    assert run_examples.run_plain(row, fixture, out)
    assert out.read_text() == "next example\n"


def test_driven_server_receives_eof_after_a_split_reply(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    row = next(row for row in run_examples.parse_table(run_examples.TABLE) if row.driver)
    program = """
import select, sys, time
assert 'initialize' in sys.stdin.readline()
print('{"jsonrpc":"2.0","method":"notice","params":{"result":"serverInfo"}}', flush=True)
print('{"jsonrpc":"2.0","id":2,"result":{"serverInfo":{}}}', flush=True)
assert not select.select([sys.stdin], [], [], 0.1)[0]
print('{"jsonrpc":"2.0","id":1,"res', end="", flush=True)
time.sleep(0.05)
print('ult":{"serverInfo":{}}}', flush=True)
assert not sys.stdin.read()
"""
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 4)
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: [sys.executable, "-c", program])
    out = tmp_path / "out"
    assert run_examples.run_driven(row, run_examples.Fixture(tmp_path), out)
    assert out.read_bytes().endswith(b'{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{}}}\n')


@pytest.mark.parametrize(
    "reply",
    [
        {"id": 1, "error": {"code": -32602, "message": "bad request"}},
        {"id": 2, "result": {"serverInfo": {}}},
        {"id": 1, "result": {}},
        {"id": True, "result": {"serverInfo": {}}},
        {"id": 1, "error": {}, "result": {"serverInfo": {}}},
    ],
)
def test_driven_server_requires_the_initialize_result(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    reply: dict[str, object],
) -> None:
    row = next(row for row in run_examples.parse_table(run_examples.TABLE) if row.driver)
    message = json.dumps({"jsonrpc": "2.0", **reply})
    program = f"""
import json, sys
assert json.loads(sys.stdin.readline())["method"] == "initialize"
print(json.dumps({{"jsonrpc": "2.0", "method": "notice", "params": {{"result": "serverInfo"}}}}))
print({message!r}, flush=True)
"""
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: [sys.executable, "-c", program])
    out = tmp_path / "out"
    assert not run_examples.run_driven(row, run_examples.Fixture(tmp_path), out)
    assert "serverInfo" in out.read_text()
    assert "initialize" in capsys.readouterr().err


def test_driven_server_receives_eof_after_an_initialize_error(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    row = next(row for row in run_examples.parse_table(run_examples.TABLE) if row.driver)
    program = """
import sys
assert 'initialize' in sys.stdin.readline()
print('{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad request"}}', flush=True)
assert not sys.stdin.read()
print("closed")
"""
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 2)
    monkeypatch.setattr(run_examples, "cargo_run", lambda *_: [sys.executable, "-c", program])
    out = tmp_path / "out"
    assert not run_examples.run_driven(row, run_examples.Fixture(tmp_path), out)
    assert out.read_text().endswith("closed\n")
    assert "initialize" in capsys.readouterr().err


@pytest.mark.parametrize(
    ("finish", "failure", "diagnostic"),
    [
        ("sys.exit(0)", None, ""),
        ("sys.exit(42)", "sandbox/exit", "sandbox/inspect exited with status 42"),
        ("time.sleep(4)", "sandbox/timeout", "sandbox/inspect timed out"),
    ],
)
def test_sandbox_probe_requires_success_after_the_expected_diagnostic(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    finish: str,
    failure: str | None,
    diagnostic: str,
) -> None:
    cargo = tmp_path / "cargo"
    cargo.write_text(
        f"#!{sys.executable}\n"
        "import sys, time\n"
        "print('no tmux server at example/default', flush=True)\n"
        f"{finish}\n"
    )
    cargo.chmod(0o700)
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setattr(run_examples, "EXAMPLE_SECONDS", 1.5)
    out = tmp_path / "probe"
    assert run_examples.sandbox_probe(run_examples.Fixture(tmp_path), out) == failure
    assert b"example/default" in out.read_bytes()
    assert diagnostic in capsys.readouterr().err


def test_a_row_is_eight_fields_and_a_short_row_is_padded() -> None:
    (row,) = run_examples.parse_table("libtmux | scratch | test-support | | | hello from tmux\n")
    assert (row.crate, row.example, row.features) == ("libtmux", "scratch", "test-support")
    assert (row.arguments, row.driver, row.expect, row.needs) == ("", "", "hello from tmux", "")
    assert row.arena_artifact == ""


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


@pytest.mark.parametrize(
    ("version", "qualified"),
    [
        ("3.5a", False),
        ("3.6-rc1", False),
        ("next-3.6", False),
        ("3.6", True),
        ("3.6b", True),
        ("next-3.7", True),
        ("3.8", True),
        ("garbage", False),
    ],
)
def test_program_examples_need_tmux_3_6_or_later(version: str, qualified: bool) -> None:
    assert run_examples.program_qualified(version) is qualified


def test_a_program_example_is_skipped_on_an_older_daemon() -> None:
    rows = {row.key: row for row in run_examples.parse_table(run_examples.TABLE)}
    program = rows["libtmux|run_program"]
    assert program.expected_output(control=False, program=False) is None
    assert program.expected_output(control=False, program=True) == (
        "program exited with status 3 after printing: checking"
    )
    scratch = rows["libtmux|scratch"]
    assert scratch.expected_output(control=False, program=False) == "hello from tmux"


def test_watch_explains_why_older_daemons_cannot_attach() -> None:
    rows = {row.key: row for row in run_examples.parse_table(run_examples.TABLE)}
    watch = rows["libtmux|watch"]
    assert watch.expected_output(control=False) == "managed control acquisition needs tmux"
    assert watch.expected_output(control=True) == "on the same socket"
    assert rows["libtmux|stream_output"].expected_output(control=False) is None


def test_only_a_pane_example_is_handed_the_fixture_server(tmp_path: Path) -> None:
    fixture = run_examples.Fixture(tmp_path)
    fixture.tmux_value = "/s,1,0"
    pane, plain = run_examples.parse_table(
        "libtmux | inspect | | | | examples | pane\nlibtmux | scratch | | | | hello\n"
    )
    assert run_examples.run_environment(pane, fixture)["LIBTMUX_SANDBOX_TMUX"] == "/s,1,0"
    assert "LIBTMUX_SANDBOX_TMUX" not in run_examples.run_environment(plain, fixture)


def test_a_client_example_enables_the_client_it_needs_and_no_retired_package_has_a_row() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    assert not {row.crate for row in rows} & {"libtmux-blocking", "libtmux-tokio"}
    tokio_only = {
        "api_construction",
        "api_listings",
        "api_creation",
        "api_query",
        "api_cardinality",
        "api_input",
        "api_capture",
        "inspect",
        "find",
        "scratch",
        "sweep",
        "watch",
        "matrix",
        "orchestrate",
        "recover",
    }
    for row in rows:
        if row.crate == "libtmux" and row.example in tokio_only:
            assert "tokio" in row.features.split(","), row.key


def test_the_arena_readers_have_distinct_artifacts() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    assert {row.key: row.arena_artifact for row in rows if row.arena_artifact} == {
        "libtmux|inspect": "rust-inspect",
        "libtmux|find": "rust-find",
    }


def test_an_ordinary_row_does_not_inherit_the_arena_contract(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    (row,) = run_examples.parse_table("libtmux | scratch")
    names = {
        "LIBTMUX_ARENA_DESCRIPTOR",
        "LIBTMUX_ARENA_ARTIFACT",
        "LIBTMUX_SOCKET_PATH",
        "LIBTMUX_TMUX_BIN",
    }
    for name in names:
        monkeypatch.setenv(name, "ambient")
    environment = run_examples.run_environment(row, run_examples.Fixture(tmp_path))
    assert names.isdisjoint(environment)


def test_a_cargo_example_command_names_its_crate_features_and_arguments(tmp_path: Path) -> None:
    (row,) = run_examples.parse_table("libtmux | find | query | sh | | in window | pane\n")
    command = run_examples.cargo_run(row, run_examples.Fixture(tmp_path))
    assert command[:3] == ["cargo", "run", "--quiet"]
    assert command[command.index("--manifest-path") + 1] == "crates/libtmux/Cargo.toml"
    assert command[command.index("--features") + 1] == "query"
    assert command[-2:] == ["--", "sh"]


def test_mixed_reader_runs_without_socket_arguments(tmp_path: Path) -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    mixed = next(row for row in rows if row.key == "libtmux|api_mixed")
    fixture = run_examples.Fixture(tmp_path / "private directory")
    assert mixed.features.split(",") == ["blocking", "tokio"]
    fixture.examples[mixed.key] = tmp_path / "mixed"
    assert run_examples.cargo_run(mixed, fixture)[-1:] == [str(tmp_path / "mixed")]


@pytest.mark.parametrize("key", ["libtmux|native_workflow", "libtmux|api_mixed"])
def test_copied_workflows_run_as_ordinary_readers(tmp_path: Path, key: str) -> None:
    rows = {row.key: row for row in run_examples.parse_table(run_examples.TABLE)}
    fixture = run_examples.Fixture(tmp_path)
    fixture.examples = {key: tmp_path / "copied reader"}
    command = run_examples.cargo_run(rows[key], fixture)
    assert command[1].endswith("/scripts/sandbox/sandbox_runner.py")
    assert command[-1:] == [str(tmp_path / "copied reader")]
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


def test_only_the_native_and_arena_readers_need_copied_builds() -> None:
    rows = run_examples.parse_table(run_examples.TABLE)
    readers = run_examples.native_reader_keys(rows)
    assert readers == {
        "libtmux|find",
        "libtmux|inspect",
        "libtmux|native_workflow",
        "libtmux|api_mixed",
        "libtmux|first_script",
        "libtmux|first_service",
        "libtmux|stream_output",
        "libtmux|stream_output_tokio",
        "libtmux|session_palette",
        "libtmux|scoped_control",
        "libtmux|shared_window",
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
