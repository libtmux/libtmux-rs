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
import secrets
import selectors
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from collections.abc import Generator, Iterable
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "fixture-root"))
from fixture_root import abandoned

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sandbox"))
from sandbox_runner import clean_environment

ROOT = Path(__file__).resolve().parents[2]
DEV_ROOT = Path("/tmp/libtmux-rs-dev")
SANDBOX_RUNNER = ROOT / "scripts/sandbox/sandbox_runner.py"
ARENA_PREFIX = "LIBTMUX_ARENA_EVIDENCE="

# crate | example | features | arguments | stdin driver | must print | needs | arena artifact
#
# Blank lines and `#` comments are ignored; every other row must name an
# example that exists, and every example must have a row.
#
# The needs column is a list of words: `control` for an example that needs
# control acquisition, `pane` for one that reads `$TMUX` as a process inside a
# pane does and is handed this script's server by name, and `socket` for one
# that takes the fixture socket as a command-line argument. `copied` runs the example binary retained at build time.
# `program` is for one that runs an owned program, which needs tmux 3.6.
#
# The output column names what the example must print. A leak check alone
# cannot tell whether an example addressed the fixture or demonstrated its API.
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
libtmux | api_construction | tokio,query | | | construction: private daemon started by new_session
libtmux | api_listings | tokio,query | | | listings: 1 session, 2 windows, 2 panes
libtmux | api_creation | tokio,query | | | creation: 2 windows, 4 panes
libtmux | api_query | tokio,query | | | query: prod-api
libtmux | api_cardinality | tokio,query | | | cardinality: none, one, multiple
libtmux | api_input | tokio,query | | | input: C-c is text
libtmux | api_capture | tokio,query | | | capture: first line, second line
libtmux | inspect  | tokio |    | | examples | pane | rust-inspect
libtmux | find     | tokio,query | sh | | in window | pane | rust-find
libtmux | scratch  | tokio |    |               | hello from tmux
libtmux | sweep    | tokio,test-support                            |    |               | fixture
libtmux | watch    | tokio,control-mode |    |               | on the same socket | control
libtmux | matrix   | tokio,plan,control-mode,query |    |               | every mode built the same thing: true
libtmux | orchestrate | tokio |    |               | 3 of 3 jobs finished
libtmux | recover  | tokio |    |               | is_object_gone: false
libtmux | api_mixed | blocking,tokio | | | mixed runtime | copied
libtmux | first_script | blocking | | | pane printed: ready | copied
libtmux | first_service | tokio | | | pane printed: ready | copied
libtmux | run_program | blocking | | | program exited with status 3 after printing: checking | program
libtmux | stream_output | blocking,control-mode | | | received | copied control
libtmux | stream_output_tokio | tokio,control-mode | | | received | copied control
libtmux | native_workflow | blocking,plan | | | native workflow | copied
libtmux | session_palette | blocking | examples | | Session palette restored | pane copied
libtmux | scoped_control | blocking,control-mode | | | read the build session over control | copied control
libtmux | shared_window | blocking | | | build pane survived the review link | copied
tmux-mcp | budget   |                                               |    |               | of it output schemas
tmux-mcp | surface  |                                               |    |               | answers with:
tmux-mcp | readonly |                                               |    | mcp_handshake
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

# The readonly server requires an initialize request before EOF.
INITIALIZE_ID = 1
HANDSHAKE = (
    json.dumps(
        {
            "jsonrpc": "2.0",
            "id": INITIALIZE_ID,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "run-examples", "version": "0"},
            },
        }
    ).encode()
    + b"\n"
)
EXAMPLE_SECONDS = 120
STOP_GRACE = 1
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
    arena_artifact: str

    @property
    def key(self) -> str:
        return f"{self.crate}|{self.example}"

    def needs_word(self, word: str) -> bool:
        return word in self.needs.split()

    def expected_output(self, *, control: bool, program: bool = True) -> str | None:
        """Skip examples the daemon is too old for, but check watch's fallback."""
        if self.needs_word("program") and not program:
            return None
        if control or not self.needs_word("control"):
            return self.expect
        if self.key == "libtmux|watch":
            return "managed control acquisition needs tmux"
        return None


def parse_table(text: str) -> list[Row]:
    """The rows of `text`: `#` comments and blank lines dropped, fields trimmed.

    >>> parse_table("# note\\nlibtmux | scratch | | | | hello # why\\n")
    [Row(crate='libtmux', example='scratch', features='', arguments='', driver='', expect='hello', needs='', arena_artifact='')]
    """
    rows = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        fields = [field.strip() for field in line.split("|")]
        fields += [""] * (8 - len(fields))
        rows.append(Row(*fields[:8]))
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
    return ranks_at_or_above(version, (3, 7))


def program_qualified(version: str) -> bool:
    """Whether a daemon ranks at or above 3.6 final, as `since::PROGRAM_OWNED` says.

    >>> [program_qualified(v) for v in ("3.8", "3.6", "3.6b", "3.6-rc1", "next-3.6", "next-3.7", "3.5a")]
    [True, True, True, False, False, True, False]
    """
    return ranks_at_or_above(version, (3, 6))


def ranks_at_or_above(version: str, floor: tuple[int, int]) -> bool:
    """Whether `version` is the final release `floor`, or anything that ranks above it."""
    match = VERSION.fullmatch(version.strip())
    if match is None:
        return False
    development, major, minor, suffix = match.groups()
    release = (int(major), int(minor))
    return release > floor or (
        release == floor and not development and not (suffix or "").startswith("-rc")
    )


def cargo_options(row: Row) -> list[str]:
    options = ["--quiet", "--manifest-path", f"crates/{row.crate}/Cargo.toml"]
    options += ["--example", row.example]
    if row.features:
        options += ["--features", row.features]
    return options


def native_reader_keys(rows: Iterable[Row]) -> set[str]:
    """Readers exercised as external programs against the owned private socket."""
    return {row.key for row in rows if row.needs_word("copied") or row.arena_artifact}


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
            str(SANDBOX_RUNNER),
            str(fixture.examples[row.key]),
            *arguments,
        ]
    return ["cargo", "run", *cargo_options(row), "--", *arguments]


def run_environment(row: Row, fixture: Fixture) -> dict[str, str]:
    """`cargo run`, naming the fixture server for a `pane` example and no other."""
    environ = clean_environment(os.environ)
    clear_arena(environ)
    environ.pop("LIBTMUX_SANDBOX_TMUX", None)
    if row.needs_word("pane"):
        environ["LIBTMUX_SANDBOX_TMUX"] = fixture.tmux_value
    return environ


def clear_arena(environ: dict[str, str]) -> None:
    for name in ("LIBTMUX_ARENA_DESCRIPTOR", "LIBTMUX_ARENA_ARTIFACT", "LIBTMUX_TMUX_BIN"):
        environ.pop(name, None)


def initialize_reply(line: bytes) -> bool | None:
    """Return None for notifications and replies to other requests."""
    try:
        message = json.loads(line)
    except (UnicodeDecodeError, json.JSONDecodeError):
        return False
    if not isinstance(message, dict) or "method" in message:
        return None
    request_id = message.get("id")
    if type(request_id) is not int or request_id != INITIALIZE_ID:
        return None
    result = message.get("result")
    return (
        message.get("jsonrpc") == "2.0"
        and "error" not in message
        and isinstance(result, dict)
        and isinstance(result.get("serverInfo"), dict)
    )


def relay_output(
    child: subprocess.Popen[bytes], log: BinaryIO, *, echo: bool, deadline: float
) -> bool:
    """Drain stdout and report whether a requested MCP initialisation succeeded."""
    assert child.stdout is not None
    pending = child.stdin
    initialized = pending is None
    partial = bytearray()
    if pending is not None:
        with contextlib.suppress(BrokenPipeError):
            pending.write(HANDSHAKE)
    with selectors.DefaultSelector() as ready:
        ready.register(child.stdout, selectors.EVENT_READ)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not ready.select(remaining):
                raise subprocess.TimeoutExpired(child.args, EXAMPLE_SECONDS)
            chunk = child.stdout.read(65536)
            if not chunk:
                return initialized
            if echo:
                sys.stdout.flush()
                sys.stdout.buffer.write(chunk)
                sys.stdout.buffer.flush()
            log.write(chunk)
            if pending is not None:
                partial.extend(chunk)
                if b"\n" not in chunk:
                    continue
                lines = partial.split(b"\n")
                partial = lines.pop()
                for line in lines:
                    reply = initialize_reply(bytes(line))
                    if reply is None:
                        continue
                    initialized = reply
                    pending.close()
                    pending = None
                    break


def run_example(
    name: str,
    command: list[str],
    environ: dict[str, str],
    out: Path,
    *,
    handshake: bool = False,
    probe: bool = False,
) -> int | None:
    """Bound both the reply and process exit, even when a child inherits stdout."""
    deadline = time.monotonic() + EXAMPLE_SECONDS
    with (
        out.open("wb") as log,
        subprocess.Popen(
            command,
            cwd=ROOT,
            env=environ,
            stdin=subprocess.PIPE if handshake else subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT if probe else None,
            bufsize=0,
            process_group=0,
        ) as child,
    ):
        try:
            initialized = relay_output(child, log, echo=not (handshake or probe), deadline=deadline)
            status = child.wait(timeout=max(0, deadline - time.monotonic()))
            if not initialized:
                print(f"{name} did not return serverInfo for initialize", file=sys.stderr)
                return status or 1
            return status
        except subprocess.TimeoutExpired:
            print(f"{name} timed out after {EXAMPLE_SECONDS:g}s", file=sys.stderr)
            return None
        finally:
            if child.returncode is None:
                # Keep the leader unreaped until the final signal. This reserves
                # its group ID while the sandbox has a chance to sweep its socket.
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(child.pid, signal.SIGTERM)
                    time.sleep(STOP_GRACE)
                    os.killpg(child.pid, signal.SIGKILL)
                # Give the group time to close its pipes. A descendant in
                # another group may keep writing. Popen's context manager
                # still closes our pipes and reaps the direct child.
                if child.stdin is not None and child.stdin.closed:
                    child.stdin = None
                with contextlib.suppress(subprocess.TimeoutExpired):
                    child.communicate(timeout=STOP_GRACE)


def run_plain(row: Row, fixture: Fixture, out: Path) -> bool:
    listing = ("list-sessions", "-F", "#{pid} #{start_time} #{session_id}")
    borrowed = row.needs_word("copied") or row.arena_artifact
    original = fixture.tmux(*listing) if borrowed else None
    code = run_example(row.key, cargo_run(row, fixture), run_environment(row, fixture), out)
    if original is not None and fixture.tmux(*listing) != original:
        print(f"{row.key} changed the existing sessions or daemon", file=sys.stderr)
        return False
    return code == 0


def run_driven(row: Row, fixture: Fixture, out: Path) -> bool:
    """Read a reply from the MCP example before closing its input."""
    if row.driver not in DRIVERS:
        raise SystemExit(f"unknown driver for {row.key}: {row.driver}")
    return (
        run_example(
            row.key, cargo_run(row, fixture), run_environment(row, fixture), out, handshake=True
        )
        == 0
    )


def sandbox_probe(fixture: Fixture, probe: Path) -> str | None:
    """Run `inspect` with every variable that selects a server aimed at the fixture.

    None of them hands the fixture over by name, so the example must find no
    server on the sandbox's default socket. The `pane` row of the same example
    is the control. Returns the name of the failure, or `None`.
    """
    environ = dict(os.environ)
    clear_arena(environ)
    environ.update(
        TMUX=fixture.tmux_value,
        TMUX_PANE="%0",
        LIBTMUX_SOCKET_PATH=str(fixture.socket),
        LIBTMUX_SOCKET="not-the-default",
        LIBTMUX_SOCKET_NAME="not-the-default",
    )
    environ.pop("LIBTMUX_SANDBOX_TMUX", None)
    result = run_example(
        "sandbox/inspect",
        [
            "cargo",
            "run",
            "--quiet",
            "--manifest-path",
            "crates/libtmux/Cargo.toml",
            "--example",
            "inspect",
            "--features",
            "tokio",
        ],
        environ,
        probe,
        probe=True,
    )
    if result is None:
        return "sandbox/timeout"
    text = probe.read_text(errors="replace")
    if SANDBOX_FIXTURE_PROBE in text:
        print("a variable led an example to the fixture server", file=sys.stderr)
        return "sandbox/server"
    if result != 0:
        print(f"sandbox/inspect exited with status {result}", file=sys.stderr)
        return "sandbox/exit"
    if not re.search(r"^no tmux server at .*/default$", text, re.MULTILINE):
        print("the example did not look on the sandbox default socket", file=sys.stderr)
        return "sandbox/default"
    print("no server found on the sandbox default socket")
    return None


@contextlib.contextmanager
def arena_decoy(fixture: Fixture, challenge: str) -> Generator[tuple[Fixture, Path]]:
    """Supply an ambient daemon and a client that redirects the loan to it."""
    directory = Path(tempfile.mkdtemp(prefix="arena-decoy.", dir=fixture.directory))
    decoy = Fixture(directory)
    try:
        decoy.start()
        decoy.tmux("set-option", "-g", "@libtmux_arena_challenge", challenge)
        redirect = directory / "redirect-tmux"
        redirect.write_text(
            f"#!{sys.executable}\n"
            "import os, sys\n"
            "args = sys.argv[1:]\n"
            "if '-S' in args:\n"
            f"    args[args.index('-S') + 1] = {str(decoy.socket)!r}\n"
            f"os.execvp({fixture.executable!r}, [{fixture.executable!r}, *args])\n"
        )
        redirect.chmod(0o700)
        yield decoy, redirect
    finally:
        decoy.stop()
        shutil.rmtree(directory)


def arena_probe(row: Row, fixture: Fixture, challenge: str) -> bool:
    """Verify one arena reader against both the loan and a different daemon."""
    with arena_decoy(fixture, challenge) as (decoy, redirect):
        return check_arena_reader(row, fixture, decoy, redirect, challenge)


def check_arena_reader(
    row: Row, fixture: Fixture, decoy: Fixture, redirect: Path, challenge: str
) -> bool:
    listing = ("list-sessions", "-F", "#{pid} #{start_time} #{session_id}")
    before = fixture.tmux(*listing)
    decoy_before = decoy.tmux(*listing)
    expected = {
        "artifact": row.arena_artifact,
        "challenge": challenge,
        "schema": 1,
        "server_pid": int(fixture.tmux("display-message", "-p", "#{pid}")),
        "socket_path": str(fixture.socket),
    }
    # The sandbox removes inherited selectors. Set the loan's socket only
    # in the built reader, after the sandbox has chosen its private default.
    command = [
        sys.executable,
        str(SANDBOX_RUNNER),
        "env",
        f"LIBTMUX_ARENA_DESCRIPTOR={fixture.directory}",
        f"LIBTMUX_ARENA_ARTIFACT={row.arena_artifact}",
    ]
    program = [str(fixture.examples[row.key]), *row.arguments.split()]
    environment = run_environment(row, fixture)
    environment["LIBTMUX_SANDBOX_TMUX"] = decoy.tmux_value

    def read(executable: str, *selectors: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [*command, f"LIBTMUX_TMUX_BIN={executable}", *selectors, *program],
            env=environment,
            capture_output=True,
            text=True,
            check=False,
            timeout=30,
        )

    socket_selector = f"LIBTMUX_SOCKET_PATH={fixture.socket}"
    complete = read(fixture.executable, socket_selector)
    proofs = [
        line.removeprefix(ARENA_PREFIX)
        for line in complete.stdout.splitlines()
        if line.startswith(ARENA_PREFIX)
    ]
    try:
        proof: object = json.loads(proofs[0]) if len(proofs) == 1 else None
    except json.JSONDecodeError:
        proof = None
    if complete.returncode != 0 or proof != expected or row.expect not in complete.stdout:
        print(f"{row.key} did not prove the arena loan", file=sys.stderr)
        print(complete.stdout + complete.stderr, file=sys.stderr)
        return False

    incomplete = read(fixture.executable)
    if (
        incomplete.returncode == 0
        or ARENA_PREFIX in incomplete.stdout
        or "arena descriptor requires LIBTMUX_SOCKET_PATH" not in incomplete.stderr
    ):
        print(f"{row.key} accepted an arena loan without a socket", file=sys.stderr)
        print(incomplete.stdout + incomplete.stderr, file=sys.stderr)
        return False
    wrong = read(str(redirect), socket_selector)
    if (
        wrong.returncode == 0
        or wrong.stdout
        or "arena server answered from a different socket" not in wrong.stderr
    ):
        print(f"{row.key} accepted a reply from a different daemon", file=sys.stderr)
        print(wrong.stdout + wrong.stderr, file=sys.stderr)
        return False

    hook = "after-list-sessions" if row.example == "inspect" else "after-list-panes"
    fixture.tmux("set-hook", "-g", hook, "select-pane -t %4294967295")
    try:
        refused = read(fixture.executable, socket_selector)
    finally:
        fixture.tmux("set-hook", "-gu", hook)
    if (
        refused.returncode == 0
        or ARENA_PREFIX in refused.stdout
        or "%4294967295" not in refused.stderr
    ):
        print(f"{row.key} did not report a refused arena listing", file=sys.stderr)
        print(refused.stdout + refused.stderr, file=sys.stderr)
        return False
    if fixture.tmux(*listing) != before or decoy.tmux(*listing) != decoy_before:
        print(f"{row.key} changed the arena sessions or daemon", file=sys.stderr)
        return False
    print(f"{row.arena_artifact} proved the loan and refused incomplete or failed reads")
    return True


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
        runs_programs = program_qualified(fixture.version)
        challenge = secrets.token_hex(32)
        fixture.tmux("set-option", "-g", "@libtmux_arena_challenge", challenge)

        # Built before any of them runs, so the run phase is the example's own
        # cost. A driven example measures how long its server takes to answer,
        # and a cold build inside that window reads as a server that never did.
        print(f"building {len(rows)} examples")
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

        print("\n=== sandbox: variables that name a server are not followed")
        failure = sandbox_probe(fixture, run_dir / "probe.out")
        if failure:
            failures.append(failure)

        for row in rows:
            print(f"\n=== example {row.crate}/{row.example}")
            expected = row.expected_output(control=qualified, program=runs_programs)
            if expected is None and row.needs_word("program") and not runs_programs:
                print("owned program example requires a daemon ranking at or above tmux 3.6")
                continue
            if expected is None:
                print("positive control example requires a daemon ranking at or above tmux 3.7")
                continue
            out = run_dir / f"{row.crate}.{row.example}.out"
            if row.driver:
                ran = run_driven(row, fixture, out)
                if ran:
                    print(f"answered {out.stat().st_size} bytes and shut down cleanly")
            else:
                ran = run_plain(row, fixture, out)
            if not ran:
                failures.append(row.key.replace("|", "/"))
                if row.driver:
                    print(
                        "\n".join(out.read_text(errors="replace").splitlines()[:5]), file=sys.stderr
                    )
            elif expected and expected not in out.read_text(errors="replace"):
                print(f"did not print {expected}", file=sys.stderr)
                failures.append(row.key.replace("|", "/"))
            if row.arena_artifact and not arena_probe(row, fixture, challenge):
                failures.append(f"{row.crate}/{row.example}/arena")
    finally:
        fixture.stop()
        shutil.rmtree(run_dir)

    leaked = [str(entry) for entry in abandoned(DEV_ROOT)]
    status = 0
    if failures:
        print(f"\nexamples failed: {' '.join(failures)}", file=sys.stderr)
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
        print("\nevery eligible example ran and left nothing behind")
    return status


if __name__ == "__main__":
    raise SystemExit(main())
