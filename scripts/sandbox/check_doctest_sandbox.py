#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Run the doctest canary through Cargo, inside a private directory, and with the
sandbox broken one way at a time.

    check_doctest_sandbox.py

Each broken run must fail, name what is wrong and print no value. The ambient
environment names a server throughout. Run from anywhere: the script changes to
the repository root.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Mapping, Sequence
from pathlib import Path

import sandbox_outside
from sandbox_runner import clean_environment, pick_tmux, restore_environment

ROOT = Path(__file__).resolve().parents[2]
REQUIRE_TESTS = ROOT / "scripts" / "require-tests" / "require_tests.py"
CANARY = [
    "cargo",
    "test",
    "--locked",
    "--package",
    "libtmux",
    "--features",
    "tokio",
    "--doc",
    "SandboxCanary",
]
DECOY = "/nonexistent/decoy.sock,1,0"
AMBIENT = {
    "TMUX": DECOY,
    "TMUX_PANE": "%9",
    "LIBTMUX_SOCKET": "decoy-name",
    "LIBTMUX_SOCKET_NAME": "decoy-legacy",
    "LIBTMUX_SOCKET_PATH": "/nonexistent/decoy-path.sock",
}
FAILED = "test result: FAILED. 0 passed; 1 failed"


class CheckFailed(Exception):
    """The sandbox check found something wrong; the message says what."""


def expect_failure(
    command: Sequence[str], environ: Mapping[str, str], expected: str, label: str
) -> None:
    """Run `command`; it must fail, say `expected`, and print no decoy value.

    >>> script = "print('boom: test result: FAILED. 0 passed; 1 failed'); raise SystemExit(1)"
    >>> expect_failure([sys.executable, "-c", script], {}, "boom", "a break")
    """
    result = subprocess.run(
        command,
        env=dict(environ),
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        errors="replace",
        check=False,
    )
    log = result.stdout + result.stderr
    if result.returncode == 0:
        raise CheckFailed(f"the doctest canary passed with {label}")
    if expected not in log or FAILED not in log:
        raise CheckFailed(f"the doctest canary did not fail on {label}:\n{log}")
    if "decoy" in log:
        raise CheckFailed(f"the doctest canary printed the value it was given for {label}")


def host_triple() -> str:
    """The host triple, whose runner outranks the `cfg(unix)` one in the config file."""
    output = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    for line in output.splitlines():
        if line.startswith("host: "):
            return line.removeprefix("host: ")
    raise CheckFailed("rustc did not report a host triple")


def write_tmux_elsewhere(elsewhere: Path, executable: str) -> Path:
    """A tmux whose servers listen on a socket of its own, so a bare client does
    not land on the default socket."""
    wrapper = elsewhere / "tmux"
    socket = elsewhere / "server.sock"
    wrapper.write_text(
        f"#!{sys.executable}\nimport os\nimport sys\n"
        f'os.execv({executable!r}, [{executable!r}, "-S", {str(socket)!r}, *sys.argv[1:]])\n',
        encoding="utf-8",
    )
    wrapper.chmod(0o755)
    return wrapper


def stop_servers(elsewhere: Path, environ: Mapping[str, str]) -> None:
    executable = pick_tmux(environ)
    if executable is None:
        return
    for socket in (
        elsewhere / "server.sock",
        elsewhere / "tmpdir" / f"tmux-{os.getuid()}" / "default",
    ):
        subprocess.run(
            [executable, "-S", str(socket), "kill-server"],
            env=clean_environment(environ),
            capture_output=True,
            check=False,
        )


def check(elsewhere: Path, environ: dict[str, str]) -> None:
    triple = host_triple()
    root = elsewhere / "tmpdir"
    root.mkdir(mode=0o700)
    if not sandbox_outside.make_reference(elsewhere / "reference"):
        raise CheckFailed("cannot write the reference file for the outside check")
    executable = pick_tmux(environ)
    if executable is None:
        raise CheckFailed("the doctest gate needs the selected tmux executable")
    redirected = write_tmux_elsewhere(elsewhere, executable)
    ambient = {**environ, **AMBIENT}

    def direct(*changes: str) -> list[str]:
        runner = ["env"]
        for name in AMBIENT:
            runner.extend(["-u", name])
        runner.extend([f"TMUX_TMPDIR={root}", f"LIBTMUX_TEST_SANDBOX={root}", *changes])
        return [*CANARY, "--config", f'target."{triple}".runner={json.dumps(runner)}']

    # The normal Cargo runner must clear everything supplied by the caller.
    for command in (CANARY, direct()):
        subprocess.run([sys.executable, str(REQUIRE_TESTS), *command], env=ambient, check=True)

    for name, value in AMBIENT.items():
        expect_failure(direct(f"{name}={value}"), environ, f"{name} is set", name)
    for value in ("", str(elsewhere)):
        expect_failure(
            direct(f"LIBTMUX_TEST_SANDBOX={value}"),
            environ,
            "TMUX_TMPDIR is not LIBTMUX_TEST_SANDBOX",
            "an absent or mismatched sandbox marker",
        )
    root.chmod(0o750)
    try:
        expect_failure(direct(), environ, "needs mode 0700", "a group-readable socket directory")
    finally:
        root.chmod(0o700)
    expect_failure(
        direct(f"LIBTMUX_TEST_TMUX={redirected}"),
        environ,
        "missed the sandbox's default socket",
        "a tmux that lands elsewhere",
    )


def main() -> int:
    os.chdir(ROOT)
    environ = dict(os.environ)
    restore_environment(environ)
    fixture_root = Path("/tmp/libtmux-rs-test")
    fixture_root.mkdir(mode=0o700, exist_ok=True)
    elsewhere = Path(tempfile.mkdtemp(dir=fixture_root))
    (elsewhere / "owner").write_text(f"{os.getpid()}\n")
    status = 0
    try:
        check(elsewhere, environ)
        print("the doctest canary passes in the sandbox and fails when it is broken")
    except CheckFailed as failure:
        print(failure, file=sys.stderr)
        status = 1
    finally:
        stop_servers(elsewhere, environ)
        # Read, never touched: only the servers this script started are stopped.
        outside = sandbox_outside.started_since(
            elsewhere / "reference", ["/tmp", environ.get("TMUX_TMPDIR", "")]
        )
        if outside is None:
            print("could not check for servers outside the sandbox", file=sys.stderr)
            status = 70
        elif outside:
            print(
                "a tmux server started outside the sandbox during this check; not touched",
                file=sys.stderr,
            )
            status = 70
        shutil.rmtree(elsewhere, ignore_errors=True)
    return status


if __name__ == "__main__":
    raise SystemExit(main())
