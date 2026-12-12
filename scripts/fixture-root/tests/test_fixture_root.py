"""A fixture a living run owns is left alone, and one nobody owns is reported."""

from __future__ import annotations

import os
import socket
import subprocess
import sys
import tempfile
from pathlib import Path

import fixture_root
import pytest


def dead_pid() -> int:
    child = subprocess.Popen([sys.executable, "-c", "pass"])
    child.wait()
    return child.pid


def test_a_directory_owned_by_a_living_run_is_not_a_leak(tmp_path: Path) -> None:
    (tmp_path / "now").mkdir()
    (tmp_path / "now" / "owner").write_text(f"{os.getpid()}\n")
    assert fixture_root.abandoned(tmp_path) == []


@pytest.mark.parametrize("leave_directory", [False, True])
def test_owner_disappears_during_a_scan(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, leave_directory: bool
) -> None:
    directory = tmp_path / "ending"
    directory.mkdir()
    owner = directory / "owner"
    owner.write_text(f"{os.getpid()}\n")
    read = Path.read_text

    def teardown(path: Path) -> str:
        if path == owner:
            owner.unlink()
            if not leave_directory:
                directory.rmdir()
        return read(path)

    monkeypatch.setattr(Path, "read_text", teardown)
    assert fixture_root.abandoned(tmp_path) == ([directory] if leave_directory else [])


def test_a_dangling_symlink_is_still_a_leak(tmp_path: Path) -> None:
    link = tmp_path / "left"
    link.symlink_to(tmp_path / "gone")
    assert fixture_root.abandoned(tmp_path) == [link]


def test_an_unreadable_owner_is_no_proof_of_a_live_process(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    directory = tmp_path / "restricted"
    directory.mkdir()
    owner = directory / "owner"
    owner.write_text(f"{os.getpid()}\n")

    def denied(path: Path) -> str:
        raise PermissionError(path)

    monkeypatch.setattr(Path, "read_text", denied)
    assert fixture_root.abandoned(tmp_path) == [directory]


def test_a_directory_owned_by_a_run_that_is_gone_is_a_leak(tmp_path: Path) -> None:
    (tmp_path / "old").mkdir()
    (tmp_path / "old" / "owner").write_text(f"{dead_pid()}\n")
    assert fixture_root.abandoned(tmp_path) == [tmp_path / "old"]


@pytest.mark.parametrize("owner", ["not a pid", "0", "-1", "9" * 30])
def test_an_owner_file_that_names_no_process_is_a_leak(tmp_path: Path, owner: str) -> None:
    (tmp_path / "odd").mkdir()
    (tmp_path / "odd" / "owner").write_text(owner)
    assert fixture_root.abandoned(tmp_path) == [tmp_path / "odd"]


def test_a_file_with_no_owner_and_no_server_is_a_leak(tmp_path: Path) -> None:
    (tmp_path / "stray").write_text("")
    assert fixture_root.abandoned(tmp_path) == [tmp_path / "stray"]


def test_a_socket_nothing_answers_on_is_a_leak(tmp_path: Path) -> None:
    path = tmp_path / "stale.sock"
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(path))
    listener.close()
    assert path.is_socket()
    assert fixture_root.abandoned(tmp_path) == [path]


def test_a_socket_a_server_answers_on_is_in_use() -> None:
    env = fixture_root.clean_environment(os.environ)
    tmux = fixture_root.pick_tmux(env)
    if tmux is None:
        pytest.skip("needs the selected tmux")
    env["SHELL"] = "/bin/sh"
    fixture_root.DEFAULT_ROOT.mkdir(mode=0o700, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=fixture_root.DEFAULT_ROOT) as owned:
        directory = Path(owned)
        path = directory / "live.sock"
        command = [tmux, "-f", "/dev/null", "-S", str(path)]
        subprocess.run(
            [*command, "new-session", "-d"], check=True, env=env, stdin=subprocess.DEVNULL
        )
        try:
            assert fixture_root.abandoned(directory) == []
        finally:
            subprocess.run([*command, "kill-server"], check=True, env=env, capture_output=True)


def test_an_absent_root_leaks_nothing_and_says_so(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    assert fixture_root.main([str(tmp_path / "missing")]) == 0
    assert capsys.readouterr().out == "fixture root absent\n"


def test_a_clean_root_passes(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    assert fixture_root.main([str(tmp_path)]) == 0
    assert capsys.readouterr().out == "fixture root clean\n"


def test_a_leak_fails_and_names_what_is_left(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    (tmp_path / "stray").write_text("")
    assert fixture_root.main([str(tmp_path)]) == 1
    err = capsys.readouterr().err
    assert "the fixture root still holds:\n  stray\n" in err
    assert "TestServer" in err


def test_liveness_probe_uses_the_selected_tmux_and_clears_server_selectors(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    selected = tmp_path / "selected tmux"
    selected.write_text(
        "#!/bin/sh\n"
        'test -z "${TMUX+x}${TMUX_PANE+x}${LIBTMUX_SOCKET+x}'
        '${LIBTMUX_SOCKET_PATH+x}${LIBTMUX_SOCKET_NAME+x}" || exit 1\n'
        'test "$1" = "-N" && test "$2" = "-S" && test "$4" = "list-sessions"\n'
    )
    selected.chmod(0o700)
    monkeypatch.setenv("LIBTMUX_TEST_TMUX", str(selected))
    for name in (
        "TMUX",
        "TMUX_PANE",
        "LIBTMUX_SOCKET",
        "LIBTMUX_SOCKET_PATH",
        "LIBTMUX_SOCKET_NAME",
    ):
        monkeypatch.setenv(name, "inherited")
    assert fixture_root.server_answers(tmp_path / "socket")
