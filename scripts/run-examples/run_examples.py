#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Run every shipped example to completion and prove it left nothing behind.

    run_examples.py

`cargo test --all-targets` compiles an example and never runs it, so an example
that fails at runtime passes every other gate. This runs each one against a
server this script owns rather than whatever the reader happens to have, and
fails when one exits nonzero or leaves a socket in the shared root.

`TABLE` is the other half of that. Naming the examples to run made adding one a
silent no-op: the new file compiled, this gate never called it, and nothing
said so. Three `tmux-mcp` examples sat unrun that way. So the table is checked
against `cargo metadata` before anything runs, in both directions: an example
with no row fails, and a row naming no example fails, which is what catches a
rename rather than only an addition.
"""

from __future__ import annotations

import contextlib
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "fixture-root"))
from fixture_root import abandoned

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sandbox"))
from sandbox_runner import clean_environment

ROOT = Path(__file__).resolve().parents[2]
DEV_ROOT = Path("/tmp/libtmux-rs-dev")

# crate | example | features | arguments | stdin driver | must print | needs
#
# Blank lines and `#` comments are ignored; every other row must name an
# example that exists, and every example must have a row.
#
# The last column is a list of words: `control` for an example that needs
# control acquisition, `pane` for one that reads `$TMUX` as a process inside a
# pane does and is handed this script's server by name, and `socket` for one
# that takes the fixture socket as a command-line argument. `copied` runs the example binary retained at build time.
#
# The column before it is what the example must print, and it answers two
# questions a leak check cannot.
#
# Containment: `inspect` and `find` resolve their server with
# `Server::from_env().or_else(|_| Server::new())`, so a `$TMUX` this script
# failed to hand them would send them to the default server of whoever runs
# this, where they would run perfectly, create nothing, and leave no socket
# behind to notice. Naming a session this script made can only come from this
# server.
#
# Demonstration: an example that runs and shows nothing passes an exit-code
# check. `find` searched for `sh` against a fixture running the login shell and
# matched nothing every time; `scratch` printed a line count and none of the
# session it built. Naming what each is for makes that a failure.
TABLE = """
libtmux-tokio | api_construction | query | | | construction: private daemon started by new_session
libtmux-tokio | api_listings | query | | | listings: 1 session, 2 windows, 2 panes
libtmux-tokio | api_creation | query | | | creation: 2 windows, 4 panes
libtmux-tokio | api_query | query | | | query: prod-api
libtmux-tokio | api_cardinality | query | | | cardinality: none, one, multiple
libtmux-tokio | api_input | query | | | input: C-c is text
libtmux-tokio | api_capture | query | | | capture: first line, second line
libtmux-tokio | inspect  |                                               |    |               | examples | pane
libtmux-tokio | find     | query                                         | sh |               | in window | pane
libtmux-tokio | scratch  |  |    |               | hello from tmux
libtmux-tokio | sweep    | test-support                                  |    |               | fixture
libtmux-tokio | watch    | control-mode |    |               | on the same socket | control
libtmux-tokio | matrix   | plan,control-mode,query |    |               | every mode built the same thing: true
libtmux-tokio | orchestrate |  |    |               | 3 of 3 jobs finished
libtmux-tokio | recover  |  |    |               | is_object_gone: false
libtmux | api_mixed | blocking,tokio | | | mixed runtime | socket copied
libtmux-blocking | native_workflow | plan | | | native workflow | socket copied
libtmux | native_workflow | blocking,plan | | | native workflow | socket copied
tmux-mcp | budget   |                                               |    |               | of it output schemas
tmux-mcp | surface  |                                               |    |               | answers with:
tmux-mcp | readonly |                                               |    | mcp_handshake | serverInfo
tmux-mcp | run_and_wait |                                           |    |               | waited: Matched | control
tmux-mcp | follow   |                                               |    |               | saw 200 of 200 lines, missed: false | control
tmux-mcp | refused  |                                               |    |               | send_keys refused: Mcp error: -32602: tool send_keys is not offered
tmux-mcp | wire_capture | | | | wire capture: visible screen, 23 older rows omitted
tmux-mcp | wire_navigation | | | | wire navigation: session $1, window @4 at index 2, pane %3
tmux-mcp | wire_environment | | | | wire environment: withheld values and removed names remain distinct
tmux-mcp | wire_input | | | | wire input: literal text, named keys and byte counts
tmux-mcp | wire_observation | | | | wire observation: deadline and a capped search are incomplete outcomes
tmux-workspace | build |                                              |    |               | built editor: 2 panes
tmux-workspace | strict |                                             |    |               | strict: refused: workspace configuration is invalid at line 8
"""

# `readonly` is a server: it runs until its client hangs up, and hanging up
# before it has initialised is the one case it reports as an error, because a
# client that never spoke never started. So the gate has to be that client.
# Waiting for the reply rather than sleeping a fixed span keeps this from
# asserting how fast the machine is; the cap only stops a wedge from hanging
# the gate. The request is written before the polling starts, and that ordering
# is what makes the cap safe rather than merely generous: the line is already
# in the pipe, so a poll that gives up still leaves a server that reads it,
# answers, sees EOF and exits clean.
HANDSHAKE = (
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":'
    '{"protocolVersion":"2024-11-05","capabilities":{},'
    '"clientInfo":{"name":"run-examples","version":"0"}}}\n'
)
EXAMPLE_SECONDS = 120
TERMINATE_SECONDS = 2
HANDSHAKE_SECONDS = 30
PIPE_POLL_SECONDS = 0.05
DRIVERS = ("mcp_handshake",)

SANDBOX_FIXTURE_PROBE = "examples (2 windows"


@dataclass(frozen=True)
class Row:
    crate: str
    example: str
    features: str
    arguments: str
    driver: str
    expect: str
    needs: str

    @property
    def key(self) -> str:
        return f"{self.crate}|{self.example}"

    def needs_word(self, word: str) -> bool:
        return word in self.needs.split()


def parse_table(text: str) -> list[Row]:
    """The rows of `text`: `#` comments and blank lines dropped, fields trimmed.

    >>> parse_table("# note\\nlibtmux-tokio | scratch | | | | hello # why\\n")
    [Row(crate='libtmux-tokio', example='scratch', features='', arguments='', driver='', expect='hello', needs='')]
    """
    rows = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        fields = [field.strip() for field in line.split("|")]
        fields += [""] * (7 - len(fields))
        rows.append(Row(*fields[:7]))
    return rows


def compare(declared: Iterable[str], existing: Iterable[str]) -> tuple[list[str], list[str]]:
    """The examples with no row, and the rows with no example.

    >>> compare(["a|x", "a|y"], ["a|y", "a|z"])
    (['a|z'], ['a|x'])
    """
    declared, existing = set(declared), set(existing)
    return sorted(existing - declared), sorted(declared - existing)


def workspace_examples() -> list[str]:
    """What the workspace ships, asked of Cargo rather than of the filesystem.

    A crate may place its examples anywhere, and a second crate growing one is
    exactly the case a path glob under `crates/libtmux` missed.
    """
    output = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return [
        f"{package['name']}|{target['name']}"
        for package in json.loads(output)["packages"]
        for target in package["targets"]
        if "example" in target["kind"]
    ]


VERSION = re.compile(r"(next-)?([0-9]+)\.([0-9]+)([a-z]|-rc[0-9]*)?")


def control_qualified(version: str) -> bool:
    """Whether a daemon ranks at or above 3.7 final, as `since::CONTROL_ACQUISITION` says.

    That is `3.7` and later numbered releases, plus a development build of a
    later minor, such as `next-3.9`. `next-3.7` and 3.7 release candidates rank
    below 3.7 final.

    >>> [control_qualified(v) for v in ("3.8", "3.7", "3.7b", "3.7-rc1", "next-3.7", "next-3.9", "3.6b")]
    [True, True, True, False, False, True, False]
    """
    match = VERSION.fullmatch(version.strip())
    if match is None:
        return False
    development, major, minor, suffix = match.groups()
    release = (int(major), int(minor))
    return release > (3, 7) or (
        release == (3, 7) and not development and not (suffix or "").startswith("-rc")
    )


def cargo_options(row: Row) -> list[str]:
    options = ["--quiet", "--manifest-path", f"crates/{row.crate}/Cargo.toml"]
    options += ["--example", row.example]
    if row.features:
        options += ["--features", row.features]
    return options


def native_reader_keys(rows: Iterable[Row]) -> set[str]:
    """Readers exercised as external programs against the owned private socket."""
    return {row.key for row in rows if row.needs_word("copied")}


def cargo_build(row: Row, readers: set[str]) -> list[str]:
    """Preserve compiler diagnostics while recording a needed reader's path."""
    command = ["cargo", "build", *cargo_options(row)]
    if row.key in readers:
        command.append("--message-format=json-render-diagnostics")
    return command


def example_executable(output: str, row: Row) -> Path:
    """The executable Cargo built for this example, rather than a dependency."""
    artifacts = [json.loads(line) for line in output.splitlines() if line.strip()]
    paths = [
        Path(artifact["executable"])
        for artifact in artifacts
        if artifact.get("reason") == "compiler-artifact"
        and artifact.get("target", {}).get("name") == row.example
        and "example" in artifact.get("target", {}).get("kind", [])
        and artifact.get("executable")
    ]
    if len(paths) != 1:
        raise ValueError(f"expected one executable for {row.key}, found {len(paths)}")
    return paths[0]


class Fixture:
    """A tmux server this script owns, which the `pane` examples are handed by name."""

    def __init__(self, directory: Path) -> None:
        self.environ = clean_environment(os.environ)
        self.executable = self.environ.get("LIBTMUX_TEST_TMUX", "tmux")
        self.directory = directory
        self.socket = directory / "server.sock"
        self.tmux_value = ""
        self.version = ""
        self.examples: dict[str, Path] = {}

    def tmux(self, *arguments: str) -> str:
        return subprocess.run(
            [self.executable, "-f", "/dev/null", "-S", str(self.socket), *arguments],
            env=self.environ,
            capture_output=True,
            stdin=subprocess.DEVNULL,
            text=True,
            check=True,
            timeout=10,
        ).stdout.strip()

    def start(self) -> None:
        # Who to ask about, later. A run still going owns its directory; one
        # whose owner is gone left it behind. `just fixture-root` decides the
        # same way.
        (self.directory / "owner").write_text(f"{os.getpid()}\n")
        # `inspect` and `find` read `$TMUX`, which is how a process inside a
        # pane finds the server it belongs to. Handing them a socket this
        # script owns keeps them off the reader's own server while still
        # exercising the path they document. The second window runs `sh`
        # rather than the login shell because `find` searches for it.
        self.tmux("new-session", "-d", "-s", "examples")
        self.tmux("new-window", "-d", "-n", "second", "sh")
        pid = self.tmux("display-message", "-p", "#{pid}")
        # What a pane of that server exports. Cargo's sandbox removes `TMUX`, so
        # the `pane` examples are handed it by name through `LIBTMUX_SANDBOX_TMUX`.
        self.tmux_value = f"{self.socket},{pid},0"
        self.version = self.tmux("display-message", "-p", "#{version}")

    def stop(self) -> None:
        try:
            self.tmux("kill-server")
        except subprocess.CalledProcessError as error:
            if self.socket.exists():
                raise RuntimeError(f"kill-server failed; retained {self.directory}") from error
            return

        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            try:
                with socket.socket(socket.AF_UNIX) as probe:
                    probe.settimeout(0.1)
                    probe.connect(str(self.socket))
            except (FileNotFoundError, ConnectionRefusedError):
                return
            except TimeoutError:
                pass
            time.sleep(0.05)
        raise RuntimeError(f"server still listening; retained {self.directory}")


def cargo_run(row: Row, fixture: Fixture) -> list[str]:
    """The `cargo run` command for a row; its environment is `run_environment`."""
    arguments = row.arguments.split()
    if row.needs_word("socket"):
        arguments.append(str(fixture.socket))
    if row.needs_word("copied"):
        return [
            sys.executable,
            str(ROOT / "scripts/sandbox/sandbox_runner.py"),
            str(fixture.examples[row.key]),
            *arguments,
        ]
    return ["cargo", "run", *cargo_options(row), "--", *arguments]


def run_environment(row: Row, fixture: Fixture) -> dict[str, str]:
    """`cargo run`, naming the fixture server for a `pane` example and no other."""
    environ = clean_environment(os.environ)
    environ.pop("LIBTMUX_SANDBOX_TMUX", None)
    if row.needs_word("pane"):
        environ["LIBTMUX_SANDBOX_TMUX"] = fixture.tmux_value
    return environ


def exited(child: subprocess.Popen[bytes]) -> bool:
    """Observe exit while keeping the child PID available for group cleanup."""
    return os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None


def run_to_deadline(
    child: subprocess.Popen[bytes],
    relay: subprocess.Popen[bytes] | None = None,
    response: BinaryIO | None = None,
) -> bool:
    """Wait for the example and its output relay without reaping either."""
    started = time.monotonic()
    deadline = started + EXAMPLE_SECONDS
    handshake_until = started + HANDSHAKE_SECONDS
    result_key = b'"result"'
    previous = b""
    stdin = child.stdin
    if stdin is not None:
        with contextlib.suppress(BrokenPipeError):
            stdin.write(HANDSHAKE.encode())
            stdin.flush()

    while True:
        if exited(child) and (relay is None or exited(relay)):
            return True
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return False
        if response is not None and stdin is not None and not stdin.closed:
            chunk = previous + response.read(65536)
            previous = chunk[-(len(result_key) - 1) :]
            if result_key in chunk or time.monotonic() >= handshake_until:
                with contextlib.suppress(BrokenPipeError):
                    stdin.close()
        time.sleep(min(remaining, PIPE_POLL_SECONDS))


def run_example(
    name: str,
    command: Sequence[str],
    environ: Mapping[str, str],
    out: Path,
    *,
    live: bool = False,
    drive: bool = False,
    merge_stderr: bool = False,
) -> subprocess.Popen[bytes] | None:
    """Run and reap one example. Report a deadline or failed output relay."""
    child: subprocess.Popen[bytes] | None = None
    relay: subprocess.Popen[bytes] | None = None
    children: list[subprocess.Popen[bytes]] = []
    completed = False
    with contextlib.ExitStack() as scope:
        try:
            if live:
                # The relay can stop when stdout stalls. The owner never writes to it.
                relay = scope.enter_context(
                    subprocess.Popen(
                        ["tee", str(out)], stdin=subprocess.PIPE, start_new_session=True
                    )
                )
                children.append(relay)
                assert relay.stdin is not None
                destination = relay.stdin
            else:
                destination = scope.enter_context(out.open("wb"))
            child = scope.enter_context(
                subprocess.Popen(
                    command,
                    cwd=ROOT,
                    start_new_session=True,
                    env=environ,
                    stdin=subprocess.PIPE if drive else subprocess.DEVNULL,
                    stdout=destination,
                    stderr=subprocess.STDOUT if merge_stderr else None,
                )
            )
            children.append(child)
            if relay is not None:
                destination.close()
            response = scope.enter_context(out.open("rb")) if drive else None
            completed = run_to_deadline(child, relay, response)
        finally:
            if not completed:
                try:
                    if child is not None:
                        with contextlib.suppress(ProcessLookupError):
                            os.killpg(child.pid, signal.SIGTERM)
                            # Cargo can exit before its sandbox runner finishes the sweep.
                            time.sleep(TERMINATE_SECONDS)
                finally:
                    for process in reversed(children):
                        with contextlib.suppress(ProcessLookupError):
                            os.killpg(process.pid, signal.SIGKILL)
    if not completed:
        print(f"{name} exceeded its {EXAMPLE_SECONDS}s deadline", file=sys.stderr)
        return None
    if relay is not None and relay.returncode != 0:
        print(f"{name} could not record stdout", file=sys.stderr)
        return None
    return child


def run_plain(row: Row, fixture: Fixture, out: Path) -> bool:
    listing = ("list-sessions", "-F", "#{pid} #{start_time} #{session_id}")
    original = fixture.tmux(*listing) if row.needs_word("copied") else None
    child = run_example(
        row.key, cargo_run(row, fixture), run_environment(row, fixture), out, live=True
    )
    if original is not None and fixture.tmux(*listing) != original:
        print(f"{row.key} changed the existing sessions or daemon", file=sys.stderr)
        return False
    if child is None:
        return False
    return child.returncode == 0


def run_driven(row: Row, fixture: Fixture, out: Path) -> bool:
    """Run an example whose stdin is written by a driver, and only stdout is kept."""
    if row.driver not in DRIVERS:
        raise SystemExit(f"unknown driver for {row.key}: {row.driver}")
    child = run_example(
        row.key, cargo_run(row, fixture), run_environment(row, fixture), out, drive=True
    )
    if child is None:
        return False
    return child.returncode == 0


def sandbox_probe(fixture: Fixture, probe: Path) -> str | None:
    """Run `inspect` with every variable that selects a server aimed at the fixture.

    None of them hands the fixture over by name, so the example must find no
    server on the sandbox's default socket. The `pane` row of the same example
    is the control. Returns the name of the failure, or `None`.
    """
    environ = dict(os.environ)
    environ.update(
        TMUX=fixture.tmux_value,
        TMUX_PANE="%0",
        LIBTMUX_SOCKET_PATH=str(fixture.socket),
        LIBTMUX_SOCKET="not-the-default",
        LIBTMUX_SOCKET_NAME="not-the-default",
    )
    environ.pop("LIBTMUX_SANDBOX_TMUX", None)
    row = Row("libtmux-tokio", "inspect", "", "", "", "", "")
    child = run_example(
        "sandbox/inspect", cargo_run(row, fixture), environ, probe, merge_stderr=True
    )
    if child is None:
        return "sandbox/deadline"
    text = probe.read_text(errors="replace")
    if SANDBOX_FIXTURE_PROBE in text:
        print("a variable led an example to the fixture server", file=sys.stderr)
        return "sandbox/server"
    if not re.search(r"^no tmux server at .*/default$", text, re.MULTILINE):
        print("the example did not look on the sandbox default socket", file=sys.stderr)
        return "sandbox/default"
    print("no server found on the sandbox default socket", file=sys.stderr)
    return None


def main() -> int:
    os.chdir(ROOT)
    rows = parse_table(TABLE)
    unlisted, missing = compare((row.key for row in rows), workspace_examples())
    if unlisted or missing:
        print("the example table does not match the workspace:", file=sys.stderr)
        if unlisted:
            print(f"  shipped but never run: {' '.join(unlisted)}", file=sys.stderr)
        if missing:
            print(f"  named here but absent:  {' '.join(missing)}", file=sys.stderr)
        print(
            "\nAdd a row to `TABLE` in this script, or remove the stale one.\n"
            "A row names the crate, the example, its features, its arguments,\n"
            "and optionally a function to write its stdin.",
            file=sys.stderr,
        )
        return 1

    DEV_ROOT.mkdir(parents=True, exist_ok=True)
    run_dir = Path(tempfile.mkdtemp(prefix="examples.", dir=DEV_ROOT))
    fixture = Fixture(run_dir)
    failures: list[str] = []
    try:
        fixture.start()
        qualified = control_qualified(fixture.version)

        # Built before any of them runs, so the run phase is the example's own
        # cost. A driven example measures how long its server takes to answer,
        # and a cold build inside that window reads as a server that never did.
        print(f"building {len(rows)} examples", file=sys.stderr)
        readers = native_reader_keys(rows)
        for row in rows:
            built = subprocess.run(
                cargo_build(row, readers),
                cwd=ROOT,
                stdout=subprocess.PIPE if row.key in readers else None,
                text=True,
                check=False,
            )
            if built.returncode != 0:
                return built.returncode
            if row.key in readers:
                # Both clients ship `native_workflow`; Cargo's unhashed executable
                # path is reused, so retain each build before another can replace it.
                executable = example_executable(built.stdout, row)
                copied = run_dir / "examples" / row.crate / row.example
                copied.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(executable, copied)
                fixture.examples[row.key] = copied

        print("\n=== sandbox: variables that name a server are not followed", file=sys.stderr)
        failure = sandbox_probe(fixture, run_dir / "probe.out")
        if failure:
            failures.append(failure)

        for row in rows:
            print(f"\n=== example {row.crate}/{row.example}", file=sys.stderr)
            if row.needs_word("control") and not qualified:
                print(
                    "positive control example requires a daemon ranking at or above tmux 3.7",
                    file=sys.stderr,
                )
                continue
            out = run_dir / f"{row.crate}.{row.example}.out"
            if row.driver:
                ran = run_driven(row, fixture, out)
                if ran:
                    print(
                        f"answered {out.stat().st_size} bytes and shut down cleanly",
                        file=sys.stderr,
                    )
            else:
                ran = run_plain(row, fixture, out)
            if not ran:
                failures.append(row.key.replace("|", "/"))
                if row.driver:
                    print(
                        "\n".join(out.read_text(errors="replace").splitlines()[:5]), file=sys.stderr
                    )
            elif row.expect and row.expect not in out.read_text(errors="replace"):
                print(f"did not print {row.expect}", file=sys.stderr)
                failures.append(row.key.replace("|", "/"))
    finally:
        fixture.stop()
        shutil.rmtree(run_dir)

    leaked = [str(entry) for entry in abandoned(DEV_ROOT)]
    status = 0
    if failures:
        print(f"\nexamples exited nonzero: {' '.join(failures)}", file=sys.stderr)
        status = 1
    if leaked:
        print(f"\n{DEV_ROOT} holds what nobody is using:\n" + "\n".join(leaked), file=sys.stderr)
        print(
            "\ntmux does not unlink its socket when the server exits, so whatever\n"
            "named one owns removing it. A daemon may still be answering on one of\n"
            "these, holding a pseudo-terminal per pane; check with `tmux -S <path>\n"
            "kill-server` before removing the directory.",
            file=sys.stderr,
        )
        status = 1
    if status == 0:
        print("\nevery eligible example ran and left nothing behind", file=sys.stderr)
    return status


if __name__ == "__main__":
    raise SystemExit(main())
