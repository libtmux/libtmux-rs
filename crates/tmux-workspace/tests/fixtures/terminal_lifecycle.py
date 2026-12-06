#!/usr/bin/env python3
"""Drive the native CLI through an owned Linux PTY and inspect kernel state."""

import argparse
import contextlib
import errno
import fcntl
import json
import os
import pty
import select
import signal
import subprocess
import sys
import tempfile
import termios
import time
from pathlib import Path

SUCCESS_ACTIONS = {"success", "pipe-owner-exits", "foreground-handoff"}


def terminal_session():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def reap_cli(child):
    if child.poll() is None:
        child.kill()
    return child.wait(timeout=2)


def assign_cli_terminal(old_mask):
    try:
        os.tcsetpgrp(0, os.getpgrp())
    finally:
        signal.pthread_sigmask(signal.SIG_SETMASK, old_mask)


def run_supervisor(action, argv):
    directory = Path.cwd()
    original = termios.tcgetattr(0)
    with contextlib.ExitStack() as cleanup:
        old_mask = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTTOU})
        cleanup.callback(signal.pthread_sigmask, signal.SIG_SETMASK, old_mask)
        cleanup.callback(termios.tcsetattr, 0, termios.TCSANOW, original)
        cleanup.callback(os.tcsetpgrp, 0, os.getpgrp())
        ack = directory / "ack"
        deadline = time.monotonic() + 6

        def spawn_cli():
            # This supervisor is single-threaded and the CLI checks ownership at startup.
            process = subprocess.Popen(
                argv,
                process_group=0,
                preexec_fn=lambda: assign_cli_terminal(old_mask),  # noqa: PLW1509
            )
            cleanup.callback(reap_cli, process)
            (directory / "cli.pid").write_text(str(process.pid))
            if action == "foreground-handoff":
                # Give the CLI the first turn after exec while keeping it waitable.
                ready = directory / "input-ready"
                while not ready.exists():
                    if os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT):
                        break
                    if time.monotonic() >= deadline or ack.exists():
                        raise TimeoutError("CLI did not get to terminal input")
                    time.sleep(0.005)
                if ready.exists():
                    (directory / "foreground-observed").touch()
            return process

        child = spawn_cli()
        stops = []
        while child.poll() is None and time.monotonic() < deadline and not ack.exists():
            if (directory / "pause-stop-read").exists():
                (directory / "stop-read-paused").touch()
                while (
                    not (directory / "continue-stop-read").exists()
                    and time.monotonic() < deadline
                    and not ack.exists()
                ):
                    time.sleep(0.005)
                assert (directory / "continue-stop-read").exists()
            # Wait for the kernel to report each job stop to the parent.
            try:
                stop = os.waitid(os.P_PID, child.pid, os.WSTOPPED | os.WNOHANG)
            except ChildProcessError:
                # A child exiting after poll has no stop event to report.
                if child.poll() is None:
                    raise
                break
            if stop is not None:
                stops.append(stop.si_status)
                (directory / f"cli-stop-{len(stops)}").touch()
            if (directory / "take-foreground").exists() and not (
                directory / "foreground-taken"
            ).exists():
                os.tcsetpgrp(0, os.getpgrp())
                (directory / "foreground-taken").touch()
            if (directory / "return-foreground").exists() and not (
                directory / "foreground-returned"
            ).exists():
                os.tcsetpgrp(0, child.pid)
                (directory / "foreground-returned").touch()
            time.sleep(0.005)
        status = reap_cli(child)
        result = {
            "status": status,
            "stop_signals": stops,
            "foreground": os.tcgetpgrp(0),
            "expected_foreground": child.pid,
            "termios_restored": termios.tcgetattr(0) == original,
            "termios_before": repr(original),
            "termios_after": repr(termios.tcgetattr(0)),
        }
        report_tmp = directory / "supervisor.json.tmp"
        report_tmp.write_text(json.dumps(result))
        os.replace(report_tmp, directory / "supervisor.json")
        deadline = time.monotonic() + 3
        while not ack.exists() and time.monotonic() < deadline:
            time.sleep(0.005)


def drain_terminal(master, terminal_text):
    """Read all bytes already written to the nonblocking PTY master."""
    while True:
        try:
            chunk = os.read(master, 65536)
        except BlockingIOError:
            return
        except OSError as error:
            if error.errno == errno.EIO:
                return
            raise
        if not chunk:
            return
        terminal_text.extend(chunk)


def process_state(pid):
    try:
        raw = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        return {"state": raw[0], "start": raw[19], "group": int(raw[2])}
    except (FileNotFoundError, ProcessLookupError):
        return None


def has_exited(state):
    return state is None or state["state"] in {"Z", "X"}


def terminal_descriptors(pid):
    result = []
    try:
        for fd in Path(f"/proc/{pid}/fd").iterdir():
            try:
                if os.readlink(fd).startswith("/dev/pts/"):
                    result.append(int(fd.name))
            except FileNotFoundError:
                pass
    except PermissionError:
        for _ in range(10):
            state = process_state(pid)
            if has_exited(state):
                return None
            time.sleep(0.002)
        raise
    except (FileNotFoundError, ProcessLookupError):
        return None
    return sorted(result)


def case(binary, tmux, action, append, tostop, socket_name, fixture_root):
    directory = Path(tempfile.mkdtemp(prefix="terminal-", dir=fixture_root))
    socket = Path(socket_name)
    executable_directory = directory / "bin"
    executable_directory.mkdir(mode=0o700)
    (executable_directory / "tmux").symlink_to(tmux)
    environment = dict(
        os.environ,
        HOME=str(directory),
        PATH=os.pathsep.join((str(executable_directory), os.environ.get("PATH", ""))),
        TERM="xterm-256color",
        NO_COLOR="1",
    )
    for name in (
        "TMUX",
        "TMUX_PANE",
        "LIBTMUX_SOCKET",
        "LIBTMUX_SOCKET_PATH",
        "LIBTMUX_SOCKET_NAME",
    ):
        environment.pop(name, None)

    def native(*argv):
        completed = subprocess.run(
            [tmux, "-S", str(socket), *argv],
            env=environment,
            capture_output=True,
            timeout=3,
            check=False,
        )
        if completed.returncode:
            raise RuntimeError((argv, completed.returncode, completed.stderr))
        return completed.stdout.decode().strip()

    native("-f", "/dev/null", "new-session", "-d", "-s", "keeper")
    keeper = native("list-panes", "-a", "-F", "#{pid}:#{session_id}:#{window_id}:#{pane_id}")
    assert keeper and keeper.count(":") == 3, keeper
    daemon_pid = int(keeper.split(":", 1)[0])
    daemon_fd = os.pidfd_open(daemon_pid)
    if append:
        native("new-session", "-d", "-s", "active")
        environment["TMUX_PANE"] = native("list-panes", "-t", "=active", "-F", "#{pane_id}")
        environment["TMUX"] = f"{socket},{daemon_pid},0"
    initial_active = (
        native("list-panes", "-t", "=active", "-F", "#{pid}:#{session_id}:#{window_id}:#{pane_id}")
        if append
        else None
    )
    script = directory / "before.sh"
    end = "exit 0" if action in SUCCESS_ACTIONS else "exit 7" if action == "failure" else "wait"
    script.write_text(
        "#!/bin/sh\nstty -echo\n: > input-ready\nread -r value\n"
        "[ \"$value\" = 'literal terminal input' ] || exit 8\n"
        + (
            "sleeper=$$\n"
            if action in ("success", "failure", "foreground-handoff")
            else "sleep 30 &\nsleeper=$!\n"
        )
        + "printf 'SCRIPT_STDOUT\\n'\nprintf 'SCRIPT_STDERR\\n' >&2\n"
        + 'printf \'%s %s\\n\' "$$" "$sleeper" > ready.tmp\nmv ready.tmp ready\n'
        + (
            "while [ ! -f read-again ]; do sleep 0.01; done\nread -r again\n"
            if action == "background-read"
            else ""
        )
        + end
        + "\n"
    )
    config = {
        "session_name": "active",
        "before_script": f"sh {script}",
        "start_directory": str(directory),
        "windows": [{"panes": ["blank"]}],
    }
    (directory / "workspace.json").write_text(json.dumps(config))
    master, slave = pty.openpty()
    if tostop:
        attributes = termios.tcgetattr(slave)
        attributes[3] |= termios.TOSTOP
        termios.tcsetattr(slave, termios.TCSANOW, attributes)
    os.set_blocking(master, False)
    argv = [binary, "load", "--no-progress", "--color", "never", "-S", str(socket)]
    # `-d` now always wins over `--append`, so getting a borrowed session
    # here relies on `--append` alone to skip the attach step, same as `-d`
    # otherwise does for the owned-session case.
    argv += ["--append"] if append else ["-d"]
    argv += [str(directory / "workspace.json")]
    supervisor = subprocess.Popen(
        [sys.executable, __file__, "--supervisor", action, *argv],
        cwd=directory,
        env=environment,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        preexec_fn=terminal_session,  # noqa: PLW1509
    )
    os.close(slave)
    sent_input = False
    sent_signal = False
    stop_sent = False
    first_stop = 0
    stop_observed = None
    background_observed: dict | None = None
    background_phase = 0
    pids = []
    pidfds = []
    before = {}
    descriptors = {}
    retained_leader = None
    stop_read_exit_fd = None
    terminal_text = bytearray()
    report = None
    deadline = time.monotonic() + 8
    try:
        while time.monotonic() < deadline:
            if select.select([master], [], [], 0.005)[0]:
                drain_terminal(master, terminal_text)
            if (
                not sent_input
                and (directory / "input-ready").exists()
                and (action != "foreground-handoff" or (directory / "foreground-observed").exists())
            ):
                os.write(master, b"literal terminal input\n")
                sent_input = True
            if not pids and (directory / "ready").exists():
                pids = list(set(map(int, (directory / "ready").read_text().split())))
                for pid in pids:
                    with contextlib.suppress(ProcessLookupError):
                        pidfds.append((pid, os.pidfd_open(pid)))
                for pid in pids:
                    before[pid] = process_state(pid)
                    descriptors[pid] = terminal_descriptors(pid)
            if pids and action == "pipe-owner-exits" and retained_leader is None:
                for pid in pids:
                    state = process_state(pid)
                    if state and state["state"] == "Z":
                        retained_leader = {"pid": pid, **state}
            if (
                pids
                and action in ("terminal-TSTP", "background-resume", "background-read")
                and not stop_sent
            ):
                first_stop = len(list(directory.glob("cli-stop-*"))) + 1
                if action == "background-read":
                    os.kill(int((directory / "cli.pid").read_text()), signal.SIGSTOP)
                else:
                    os.write(master, b"\x1a")
                stop_sent = True
            if stop_sent and stop_observed is None:
                cli_pid = int((directory / "cli.pid").read_text())
                state = process_state(cli_pid)
                if (directory / f"cli-stop-{first_stop}").exists():
                    stop_observed = {
                        "state": state,
                        "foreground": os.tcgetpgrp(master),
                        "echo": bool(termios.tcgetattr(master)[3] & termios.ECHO),
                    }
                    if action in ("background-resume", "background-read"):
                        (directory / "take-foreground").touch()
                        background_phase = 1
                    else:
                        os.kill(cli_pid, signal.SIGCONT)
            if background_phase == 1 and (directory / "foreground-taken").exists():
                if action == "background-read":
                    (directory / "read-again").touch()
                    if not any(
                        (state := process_state(pid)) and state["state"] == "T" for pid in pids
                    ):
                        continue
                os.kill(int((directory / "cli.pid").read_text()), signal.SIGCONT)
                background_phase = 2
            if background_phase == 2 and (directory / f"cli-stop-{first_stop + 1}").exists():
                cli_pid = int((directory / "cli.pid").read_text())
                background_observed = {
                    "state": process_state(cli_pid),
                    "foreground": os.tcgetpgrp(master),
                    "expected_foreground": supervisor.pid,
                }
                (directory / "return-foreground").touch()
                background_phase = 3
            if background_phase == 3 and (directory / "foreground-returned").exists():
                os.kill(int((directory / "cli.pid").read_text()), signal.SIGCONT)
                background_phase = 4
            if (
                stop_observed is not None
                and not sent_signal
                and os.tcgetpgrp(master) in {entry["group"] for entry in before.values() if entry}
                and (
                    action not in ("background-resume", "background-read") or background_phase == 4
                )
            ):
                os.kill(int((directory / "cli.pid").read_text()), signal.SIGTERM)
                sent_signal = True
            if pids and action == "exit-before-stop":
                (directory / "pause-stop-read").touch()
                cli_pid = int((directory / "cli.pid").read_text())
                if not sent_signal and (directory / "stop-read-paused").exists():
                    stop_read_exit_fd = os.pidfd_open(cli_pid)
                    pidfds.append((cli_pid, stop_read_exit_fd))
                    os.kill(cli_pid, signal.SIGINT)
                    sent_signal = True
                if (
                    stop_read_exit_fd is not None
                    and select.select([stop_read_exit_fd], [], [], 0)[0]
                ):
                    (directory / "continue-stop-read").touch()
            if pids and not sent_signal and action in ("INT", "TERM", "terminal-INT"):
                cli_pid = int((directory / "cli.pid").read_text())
                if action == "terminal-INT":
                    os.write(master, b"\x03")
                else:
                    os.kill(cli_pid, getattr(signal, "SIG" + action))
                sent_signal = True
            if (directory / "supervisor.json").exists():
                report = json.loads((directory / "supervisor.json").read_text())
                # The CLI exited between the last PTY read and the report.
                drain_terminal(master, terminal_text)
                break
        assert report is not None, {
            "directory": str(directory),
            "terminal": terminal_text.decode(errors="replace"),
        }
        terminal = terminal_text.decode(errors="replace")
        expected_status = 0 if action in SUCCESS_ACTIONS else 1 if action == "failure" else 130
        assert report["status"] == expected_status, (action, expected_status, report, terminal)
        if stop_sent:
            observed = report["stop_signals"][first_stop - 1 :]
            expected = signal.SIGSTOP if action == "background-read" else signal.SIGTSTP
            assert observed and observed[0] == expected, (action, report, stop_observed)
            if action in ("background-read", "background-resume"):
                assert len(observed) == 2 and observed[1] in (signal.SIGTTIN, signal.SIGSTOP), (
                    action,
                    report,
                    background_observed,
                )
        settle = time.monotonic() + 0.5
        while any(not has_exited(process_state(pid)) for pid in pids) and time.monotonic() < settle:
            time.sleep(0.005)
        after = {pid: process_state(pid) for pid in pids}
        observed_keeper = native(
            "list-panes", "-t", "=keeper", "-F", "#{pid}:#{session_id}:#{window_id}:#{pane_id}"
        )
        assert observed_keeper == keeper, (keeper, observed_keeper)
        # A failing before_script removes the session it owns; an appended
        # (borrowed) one is never touched. Either way there is nothing named
        # "active" left to query when this run both owns the session and
        # fails its before_script.
        owned_failure = action == "failure" and not append
        active = None
        if not owned_failure:
            active = native(
                "list-panes", "-t", "=active", "-F", "#{pid}:#{session_id}:#{window_id}:#{pane_id}"
            )
            assert active and all(part for row in active.splitlines() for part in row.split(":")), (
                active
            )
            assert all(row.split(":", 1)[0] == str(daemon_pid) for row in active.splitlines()), (
                active
            )
            if append and action != "success":
                assert active == initial_active, (initial_active, active)
        else:
            try:
                native("list-panes", "-t", "=active")
                raise AssertionError("a failing before_script should remove the owned session")
            except RuntimeError:
                pass
        retained = None
        # Human mode reports an owned before_script failure as one plain
        # sentence, not the machine record; only an actual interruption
        # (INT/TERM/terminal-INT et al.) still retains "Retained state: ".
        if report["status"] != 0 and not owned_failure:
            lines = terminal.splitlines()
            record = next((line for line in lines if line.startswith("Retained state: ")), None)
            assert record is not None, (action, report, lines, stop_observed, background_observed)
            retained = json.loads(record.removeprefix("Retained state: "))
            effects = retained["errors"][0]["effects"]
            assert active is not None, "the active pane was never listed"
            assert effects["session_id"] == active.split(":")[1], (effects, active)
            assert effects["owned_session"] == (not append), effects
            assert effects["stage"] == "before-script", effects
        elif owned_failure:
            assert "Retained state:" not in terminal, terminal
            assert "before_script" in terminal, terminal
        report.update(
            action=action,
            append=append,
            input_delivered=sent_input,
            signal_sent=sent_signal,
            before=before,
            after=after,
            stop_observed=stop_observed,
            background_observed=background_observed,
            descriptors=descriptors,
            retained_leader=retained_leader,
            tostop=tostop,
            keeper=keeper,
            terminal=terminal,
            active=active,
            retained=retained,
            evidence_directory=str(directory),
        )
        report["children_stopped"] = all(has_exited(state) for state in after.values())
        report["pass"] = (
            sent_input
            and bool(pids)
            and report["termios_restored"]
            and report["foreground"] == report["expected_foreground"]
            and report["children_stopped"]
            and all(fds in (None, [], [0]) for fds in descriptors.values())
            and (
                action not in ("background-resume", "background-read")
                or (
                    background_observed
                    and background_observed["state"] is not None
                    and background_observed["foreground"] == supervisor.pid
                )
            )
            and (action != "pipe-owner-exits" or retained_leader is not None)
            and (
                action != "terminal-TSTP"
                or (
                    stop_observed
                    and stop_observed["foreground"] == report["expected_foreground"]
                    and stop_observed["echo"]
                )
            )
        )
        return report
    except RuntimeError as error:
        terminal = terminal_text.decode(errors="replace")
        error.add_note(f"{action=} {report=} {terminal=}")
        raise
    finally:
        for _, fd in pidfds:
            with contextlib.suppress(ProcessLookupError):
                signal.pidfd_send_signal(fd, signal.SIGKILL)
            os.close(fd)
        (directory / "ack").touch()
        try:
            supervisor.wait(timeout=4)
        except subprocess.TimeoutExpired:
            supervisor.kill()
            supervisor.wait(timeout=2)
        os.close(master)
        os.close(daemon_fd)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--supervisor":
        run_supervisor(sys.argv[2], sys.argv[3:])
    else:
        parser = argparse.ArgumentParser()
        parser.add_argument("binary")
        parser.add_argument("tmux")
        parser.add_argument("--action", default="TERM")
        parser.add_argument("--append", action="store_true")
        parser.add_argument("--tostop", action="store_true")
        parser.add_argument("--socket", required=True)
        parser.add_argument("--fixture-root", required=True)
        args = parser.parse_args()
        result = case(
            args.binary,
            args.tmux,
            args.action,
            args.append,
            args.tostop,
            args.socket,
            args.fixture_root,
        )
        print(json.dumps(result, indent=2))
        sys.exit(0 if result["pass"] else 1)
