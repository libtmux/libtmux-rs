"""A release checks its tag, archive and registry entry before attaching the crate."""

from __future__ import annotations

import io
import json
import pathlib
import subprocess
import tomllib
from email.message import Message
from typing import Any
from urllib import request
from urllib.error import HTTPError, URLError

import pytest
import release_crate

METADATA = json.dumps(
    {
        "packages": [
            {"name": "libtmux", "version": "0.1.0"},
            {"name": "tmux-mcp", "version": "0.2.0-alpha.1"},
        ]
    }
)
VERSION_URL = "https://crates.io/api/v1/crates/tmux-mcp/0.2.0-alpha.1"
CHECKSUM = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"


class Recorder:
    """Stands in for `subprocess.run`: answers cargo with METADATA and records the rest."""

    def __init__(
        self, view_status: int = 0, metadata_status: int = 0, upload_status: int = 0
    ) -> None:
        self.view_status = view_status
        self.metadata_status = metadata_status
        self.upload_status = upload_status
        self.commands: list[list[str]] = []

    def __call__(self, command: list[str], **_: Any) -> subprocess.CompletedProcess[str]:
        self.commands.append(command)
        if command[0] == "cargo":
            return subprocess.CompletedProcess(
                command, self.metadata_status, METADATA, "no manifest"
            )
        if command[:3] == ["gh", "release", "view"]:
            return subprocess.CompletedProcess(command, self.view_status, "", "")
        return subprocess.CompletedProcess(command, self.upload_status, "", "")


def test_a_tag_splits_at_its_last_marker() -> None:
    assert release_crate.parse_tag("tmux-mcp@v0.2.0-alpha.1") == release_crate.Target(
        "tmux-mcp", "0.2.0-alpha.1"
    )
    assert release_crate.parse_tag("odd@vname@v1.0.0") == release_crate.Target("odd@vname", "1.0.0")


@pytest.mark.parametrize("tag", ["libtmux", "libtmux-v0.1.0", "v0.1.0"])
def test_a_tag_without_the_marker_is_refused(tag: str) -> None:
    with pytest.raises(release_crate.ReleaseError, match="is not <crate>@v<version>"):
        release_crate.parse_tag(tag)


def test_the_manifest_must_carry_the_crate_at_the_tagged_version() -> None:
    release_crate.check_manifest(release_crate.Target("libtmux", "0.1.0"), METADATA)
    with pytest.raises(release_crate.ReleaseError, match="no workspace member is called nothing"):
        release_crate.check_manifest(release_crate.Target("nothing", "0.1.0"), METADATA)
    with pytest.raises(
        release_crate.ReleaseError,
        match=r"libtmux is 0\.1\.0 in the manifest, but the tag says 0\.2\.0",
    ):
        release_crate.check_manifest(release_crate.Target("libtmux", "0.2.0"), METADATA)


def test_target_writes_the_outputs(tmp_path: pathlib.Path) -> None:
    output = tmp_path / "output"
    status = release_crate.main(
        ["target", "libtmux@v0.1.0"], {"GITHUB_OUTPUT": str(output)}, Recorder()
    )
    assert status == 0
    assert output.read_text(encoding="utf-8") == (
        "package=libtmux\nversion=0.1.0\ncrate_file=target/package/libtmux-0.1.0.crate\n"
    )


def test_target_writes_nothing_for_a_refused_tag(
    tmp_path: pathlib.Path, capsys: pytest.CaptureFixture[str]
) -> None:
    output = tmp_path / "output"
    status = release_crate.main(
        ["target", "libtmux@v9.9.9"], {"GITHUB_OUTPUT": str(output)}, Recorder()
    )
    assert status == 1
    assert not output.exists()
    assert "the tag says 9.9.9" in capsys.readouterr().err


def test_a_cargo_failure_is_not_a_pass(capsys: pytest.CaptureFixture[str]) -> None:
    assert release_crate.main(["target", "libtmux@v0.1.0"], {}, Recorder(metadata_status=101)) == 1
    assert "cargo metadata failed" in capsys.readouterr().err


class RegistryResponse(io.BytesIO):
    status = 200
    url = VERSION_URL


def registry_version(**changes: object) -> bytes:
    version = {
        "crate": "tmux-mcp",
        "num": "0.2.0-alpha.1",
        "checksum": CHECKSUM,
        "yanked": False,
    }
    return json.dumps({"version": version | changes}).encode()


@pytest.mark.parametrize(
    ("response", "published", "error"),
    [
        (registry_version(), "true", ""),
        (HTTPError(VERSION_URL, 404, "Not Found", Message(), None), "false", ""),
        (HTTPError("https://example.org", 404, "Not Found", Message(), None), "", "HTTP 404"),
        (HTTPError(VERSION_URL, 503, "Unavailable", Message(), None), "", "HTTP 503"),
        (URLError(TimeoutError()), "", "could not read crates.io"),
        (b"<html>Unavailable</html>", "", "invalid crates.io response"),
        (b'{"version":null}', "", "invalid crates.io response"),
        (registry_version(num="0.2.0-alpha.10"), "", "invalid crates.io response"),
        (registry_version(crate="tmux_mcp"), "", "invalid crates.io response"),
        (registry_version(checksum="abc"), "", "invalid crates.io response"),
        (registry_version(yanked=True), "", "yanked"),
        (registry_version(checksum="0" * 64), "", "checksum differs"),
    ],
)
def test_registry_checks_the_exact_published_archive(
    response: bytes | Exception,
    published: str,
    error: str,
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    def open_registry(query: request.Request, *, timeout: int) -> RegistryResponse:
        assert query.full_url == VERSION_URL
        assert timeout > 0
        if isinstance(response, Exception):
            raise response
        return RegistryResponse(response)

    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(request, "urlopen", open_registry)
    archive = tmp_path / "target/package/tmux-mcp-0.2.0-alpha.1.crate"
    archive.parent.mkdir(parents=True)
    archive.write_bytes(b"abc")
    output = tmp_path / "output"
    status = release_crate.main(
        ["registry", "tmux-mcp@v0.2.0-alpha.1"], {"GITHUB_OUTPUT": str(output)}, Recorder()
    )
    if error:
        assert status == 1
        assert error in capsys.readouterr().err
        assert not output.exists()
    else:
        assert status == 0
        assert output.read_text(encoding="utf-8") == f"published={published}\n"


def test_registry_requires_a_staged_crate_even_for_an_unpublished_version(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def missing_version(query: request.Request, *, timeout: int) -> RegistryResponse:
        raise HTTPError(query.full_url, 404, "Not Found", Message(), None)

    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(request, "urlopen", missing_version)
    output = tmp_path / "output"
    status = release_crate.main(
        ["registry", "tmux-mcp@v0.2.0-alpha.1"], {"GITHUB_OUTPUT": str(output)}, Recorder()
    )
    assert status == 1
    assert "could not read staged crate" in capsys.readouterr().err
    assert not output.exists()


def test_an_existing_release_gets_the_crate_uploaded() -> None:
    recorder = Recorder(view_status=0)
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "target/package/libtmux-0.1.0.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, recorder) == 0
    assert recorder.commands[-1] == [
        "gh",
        "release",
        "upload",
        "libtmux@v0.1.0",
        "target/package/libtmux-0.1.0.crate",
        "--repo",
        "o/r",
        "--clobber",
    ]


def test_a_missing_release_is_created_with_the_crate(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    crate = pathlib.Path("crates/libtmux")
    crate.mkdir(parents=True)
    (crate / "CHANGELOG.md").touch()
    pathlib.Path("CHANGELOG.md").write_text(
        "## Unreleased\n\nA future release.\n\n"
        "~~~md\n## 0.1.0 - 2025-04-01\nAn example.\n~~~\n"
        "## 0.1.0-alpha.1 - 2025-03-01\nOlder preview.\n"
        "## 0.1.0 - 2025-04-01\n\nUse the blocking client.\n\n"
        "[Guide][migration] and [docs](https://libtmux.org/).\n\n"
        "[migration]: crates/libtmux/docs/migration.md\n\n"
        "### Added\n\n- The full inventory.\n"
    )
    recorder = Recorder(view_status=1)
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "target/package/libtmux-0.1.0.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, recorder) == 0
    command = recorder.commands[-1]
    assert command[:4] == ["gh", "release", "create", "libtmux@v0.1.0"]
    assert "--prerelease" not in command
    assert command[command.index("--title") + 1] == "libtmux 0.1.0"
    assert command[command.index("--notes") + 1] == (
        "Use the blocking client.\n\n"
        "[Guide][migration] and [docs](https://libtmux.org/).\n\n"
        "[migration]: https://github.com/o/r/blob/libtmux@v0.1.0/crates/libtmux/docs/migration.md\n\n"
        "[libtmux changelog](https://github.com/o/r/blob/libtmux@v0.1.0/crates/libtmux/CHANGELOG.md)"
    )
    assert command[-2:] == ["--verify-tag", "target/package/libtmux-0.1.0.crate"]


def test_a_prerelease_version_makes_a_prerelease(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    pathlib.Path("CHANGELOG.md").write_text(
        "## 0.2.0-alpha.1 - 2026-01-02\nShared summary.\n"
        "## tmux-mcp 0.2.0-alpha.1 - 2026-01-01\nMCP tool selection.\n"
        "## 0.1.0 - 2025-03-01\nOlder release.\n"
    )
    target = release_crate.Target("tmux-mcp", "0.2.0-alpha.1")
    recorder = Recorder(view_status=1)
    args = ["attach", target.tag, target.package, target.version, "c.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, recorder) == 0
    command = recorder.commands[-1]
    notes = command[command.index("--notes") + 1]
    assert notes.startswith("MCP tool selection.\n\n")
    assert "Shared summary" not in notes and "Older release" not in notes
    assert "--prerelease" in command
    assert command[command.index("--notes") + 1].endswith(" This is a prerelease.")


def test_a_missing_heading_does_not_borrow_other_changes(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    pathlib.Path("CHANGELOG.md").write_text(
        "## Unreleased\nNew.\n## 0.2.0 - 2026-01-02\nOther changes.\n"
    )
    recorder = Recorder(view_status=1)
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "c.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, recorder) == 0
    command = recorder.commands[-1]
    assert (
        command[command.index("--notes") + 1]
        == "[Workspace changelog](https://github.com/o/r/blob/libtmux@v0.1.0/CHANGELOG.md)"
    )


def test_attach_without_a_changelog_does_not_link_to_a_missing_file(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    recorder = Recorder(view_status=1)
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "c.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, recorder) == 0
    command = recorder.commands[-1]
    assert command[command.index("--notes") + 1] == "`libtmux` 0.1.0."


def test_the_upload_status_is_the_commands() -> None:
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "c.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, Recorder(upload_status=3)) == 3


def test_attach_needs_the_repository(capsys: pytest.CaptureFixture[str]) -> None:
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "c.crate"]
    assert release_crate.main(args, {}, Recorder()) == 1
    assert "GITHUB_REPOSITORY is not set" in capsys.readouterr().err


@pytest.mark.parametrize(
    "argv", [[], ["target"], ["attach", "a"], ["plan"], ["publish", "a", "b"], ["unknown", "x"]]
)
def test_other_arguments_are_a_usage_error(argv: list[str]) -> None:
    assert release_crate.main(argv, {}, Recorder()) == 2


def workspace_metadata_json(version: str = "0.2.0-alpha.3", mcp_version: str | None = None) -> str:
    """Return synthetic `cargo metadata` matching the libtmux-rs workspace graph."""
    mcp_ver = version if mcp_version is None else mcp_version
    return json.dumps(
        {
            "packages": [
                {
                    "name": "libtmux",
                    "version": version,
                    "publish": None,
                    "dependencies": [
                        {"name": "libtmux-core", "req": f"={version}", "kind": None, "path": "/c"},
                    ],
                },
                {
                    "name": "libtmux-core",
                    "version": version,
                    "publish": None,
                    "dependencies": [
                        {"name": "libtmux-macros", "req": f"={version}", "kind": None, "path": "/m"}
                    ],
                },
                {"name": "libtmux-macros", "version": version, "publish": None, "dependencies": []},
                {
                    "name": "tmux-mcp",
                    "version": mcp_ver,
                    "publish": None,
                    "dependencies": [
                        {"name": "libtmux", "req": f"={version}", "kind": None, "path": "/l"}
                    ],
                },
                {
                    "name": "tmux-workspace",
                    "version": version,
                    "publish": None,
                    "dependencies": [
                        {"name": "libtmux-core", "req": f"={version}", "kind": None, "path": "/c"},
                        {"name": "libtmux", "req": f"={version}", "kind": None, "path": "/l"},
                    ],
                },
                {
                    "name": "mcp-swap",
                    "version": "0.0.0",
                    "publish": [],
                    "dependencies": [
                        {"name": "tmux-mcp", "req": "*", "kind": "dev", "path": "/mcp"}
                    ],
                },
            ]
        }
    )


class WorkspaceRunner:
    """Fake runner that handles cargo metadata, cargo package/publish, git, and gh."""

    def __init__(
        self,
        metadata: str | None = None,
        remote_tags: dict[str, str] | None = None,
        head_sha: str = "abc123def456",
        existing_releases: set[str] | None = None,
        crate_payloads: dict[str, bytes] | None = None,
    ) -> None:
        self.metadata = metadata or workspace_metadata_json()
        self.remote_tags = dict(remote_tags or {})
        self.head_sha = head_sha
        self.existing_releases = set(existing_releases or set())
        self.crate_payloads = dict(crate_payloads or {})
        self.commands: list[list[str]] = []

    def __call__(self, command: list[str], **_: Any) -> subprocess.CompletedProcess[str]:
        self.commands.append(command)
        if command[:2] == ["cargo", "metadata"]:
            return subprocess.CompletedProcess(command, 0, self.metadata, "")
        if command[:2] == ["cargo", "package"]:
            meta = json.loads(self.metadata)
            if "--workspace" in command:
                excluded = {
                    command[index + 1]
                    for index, token in enumerate(command)
                    if token == "--exclude" and index + 1 < len(command)
                }
                targets = [
                    (p["name"], p["version"]) for p in meta["packages"] if p["name"] not in excluded
                ]
            else:
                pkg = command[command.index("--package") + 1]
                ver = next(p["version"] for p in meta["packages"] if p["name"] == pkg)
                targets = [(pkg, ver)]
            for pkg, ver in targets:
                crate_path = pathlib.Path(f"target/package/{pkg}-{ver}.crate")
                crate_path.parent.mkdir(parents=True, exist_ok=True)
                crate_path.write_bytes(self.crate_payloads.get(pkg, f"{pkg}-{ver}".encode()))
            return subprocess.CompletedProcess(command, 0, "", "")
        if command[:2] == ["cargo", "publish"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        if command[:2] == ["git", "rev-parse"]:
            return subprocess.CompletedProcess(command, 0, f"{self.head_sha}\n", "")
        if command[:3] == ["git", "ls-remote", "--tags"]:
            ref = command[4]
            sha = self.remote_tags.get(ref.removeprefix("refs/tags/"))
            out = f"{sha}\t{ref}\n" if sha else ""
            return subprocess.CompletedProcess(command, 0, out, "")
        if command[:2] == ["git", "tag"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        if command[:2] == ["git", "push"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        if command[:3] == ["gh", "release", "view"]:
            tag = command[3]
            return subprocess.CompletedProcess(
                command, 0 if tag in self.existing_releases else 1, "", ""
            )
        return subprocess.CompletedProcess(command, 0, "", "")


def test_workspace_notes_use_the_plan_version_for_an_independent_crate(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    crate = pathlib.Path("crates/tmux-mcp")
    crate.mkdir(parents=True)
    (crate / "CHANGELOG.md").touch()
    pathlib.Path("CHANGELOG.md").write_text(
        "## 0.3.0 - 2026-02-02\nAnother release.\n"
        "## 0.2.0 - 2026-01-01\n\nThe clients share one API.\n"
    )
    entry = {
        "tag": "tmux-mcp@v0.3.0",
        "package": "tmux-mcp",
        "version": "0.3.0",
        "crate_file": "mcp.crate",
    }
    plan = {"tag": "workspace@v0.2.0", "crates": [entry]}
    pathlib.Path("plan.json").write_text(json.dumps(plan))
    runner = WorkspaceRunner()
    assert release_crate.main(["release", "."], {"GITHUB_REPOSITORY": "o/r"}, runner) == 0
    command = runner.commands[-1]
    notes = command[command.index("--notes") + 1]
    assert notes == (
        "The clients share one API.\n\n"
        "[tmux-mcp changelog](https://github.com/o/r/blob/tmux-mcp@v0.3.0/crates/tmux-mcp/CHANGELOG.md)"
    )


def test_workspace_plan_orders_publishable_crates_and_skips_private() -> None:
    runner = WorkspaceRunner(workspace_metadata_json("0.2.0-alpha.3", mcp_version="0.3.0-alpha.1"))
    planned, _ = release_crate.resolve_plan("workspace@v0.2.0-alpha.3", runner)
    assert [(t.package, t.version) for t in planned] == [
        ("libtmux-macros", "0.2.0-alpha.3"),
        ("libtmux-core", "0.2.0-alpha.3"),
        ("libtmux", "0.2.0-alpha.3"),
        ("tmux-workspace", "0.2.0-alpha.3"),
        ("tmux-mcp", "0.3.0-alpha.1"),
    ]


def test_the_canonical_order_names_the_published_crates_of_this_tree() -> None:
    root = pathlib.Path(__file__).resolve().parents[3]
    published = {
        manifest["package"]["name"]
        for path in (root / "crates").glob("*/Cargo.toml")
        if (manifest := tomllib.loads(path.read_text(encoding="utf-8")))["package"].get(
            "publish", True
        )
        not in (False, [])
    }
    assert set(release_crate.CANONICAL_ORDER) == published
    assert len(release_crate.CANONICAL_ORDER) == len(published)


def test_private_package_tag_is_refused() -> None:
    runner = WorkspaceRunner()
    with pytest.raises(release_crate.ReleaseError, match="not publishable"):
        release_crate.resolve_plan("mcp-swap@v0.0.0", runner)


def test_plan_fails_fast_when_external_workspace_dependency_is_missing(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    runner = WorkspaceRunner()
    monkeypatch.setattr(release_crate, "registry_checksum", lambda _target: None)
    output = tmp_path / "output"
    status = release_crate.main(
        ["plan", "libtmux@v0.2.0-alpha.3"], {"GITHUB_OUTPUT": str(output)}, runner
    )
    assert status == 1
    assert "not on crates.io" in capsys.readouterr().err
    assert not output.exists()


@pytest.mark.parametrize("package", ["workspace", "libtmux"])
@pytest.mark.parametrize("second_requirement", [False, True])
def test_plan_checks_every_exact_pin_before_skipping_a_registry_lookup(
    package: str,
    second_requirement: bool,
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    metadata = json.loads(workspace_metadata_json())
    client = next(pkg for pkg in metadata["packages"] if pkg["name"] == "libtmux")
    dependencies = client["dependencies"]
    if second_requirement:
        dependencies.append({**dependencies[0], "target": "cfg(unix)"})
    dependencies[-1]["req"] = "=0.2.0"
    runner = WorkspaceRunner(json.dumps(metadata))
    monkeypatch.setattr(release_crate, "registry_checksum", lambda _target: CHECKSUM)
    output = tmp_path / "output"
    status = release_crate.main(
        ["plan", f"{package}@v0.2.0-alpha.3"], {"GITHUB_OUTPUT": str(output)}, runner
    )
    assert status == 1
    assert "requires libtmux-core =0.2.0, but manifest is 0.2.0-alpha.3" in capsys.readouterr().err
    assert not output.exists()


def test_plan_succeeds_for_workspace_and_single_crate_with_present_dep(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    runner = WorkspaceRunner()
    monkeypatch.setattr(release_crate, "registry_checksum", lambda _target: CHECKSUM)
    output = tmp_path / "output"
    status = release_crate.main(
        ["plan", "libtmux@v0.2.0-alpha.3"], {"GITHUB_OUTPUT": str(output)}, runner
    )
    assert status == 0
    text = output.read_text(encoding="utf-8")
    assert "count=1\n" in text
    assert "tmux_workspace_version=\n" in text
    assert "tmux_mcp_version=\n" in text
    assert "libtmux_version=0.2.0-alpha.3\n" in text

    output_ws = tmp_path / "output_ws"
    status_ws = release_crate.main(
        ["plan", "workspace@v0.2.0-alpha.3"], {"GITHUB_OUTPUT": str(output_ws)}, runner
    )
    assert status_ws == 0
    ws_text = output_ws.read_text(encoding="utf-8")
    assert "count=5\n" in ws_text
    assert "tmux_workspace_version=0.2.0-alpha.3\n" in ws_text
    assert "tmux_mcp_version=0.2.0-alpha.3\n" in ws_text
    assert "libtmux_version=0.2.0-alpha.3\n" in ws_text


@pytest.mark.parametrize(
    ("name", "expected"),
    [
        ("a", "1/a"),
        ("ab", "2/ab"),
        ("abc", "3/a/abc"),
        ("libtmux", "li/bt/libtmux"),
        ("Tmux-Mcp", "tm/ux/tmux-mcp"),
    ],
)
def test_sparse_index_path_matches_cargo_layout(name: str, expected: str) -> None:
    assert release_crate.sparse_index_path(name) == expected


def test_wait_for_registry_polls_until_api_and_sparse_index_match() -> None:
    target = release_crate.Target("libtmux-core", "0.2.0-alpha.3")
    api_calls = 0
    index_calls = 0
    sleeps: list[float] = []
    clock = [0.0]

    def get_checksum(_t: release_crate.Target) -> str | None:
        nonlocal api_calls
        api_calls += 1
        return None if api_calls < 2 else CHECKSUM

    def has_index(_t: release_crate.Target, cksum: str) -> bool:
        nonlocal index_calls
        index_calls += 1
        assert cksum == CHECKSUM
        return index_calls >= 2

    def fake_sleep(seconds: float) -> None:
        sleeps.append(seconds)
        clock[0] += seconds

    release_crate.wait_for_registry(
        target,
        CHECKSUM,
        timeout_seconds=30.0,
        sleep=fake_sleep,
        monotonic=lambda: clock[0],
        checksum_lookup=get_checksum,
        index_lookup=has_index,
    )
    assert api_calls == 3
    assert index_calls == 2
    assert sleeps == [2.0, 3.0]


def test_wait_for_registry_times_out_when_index_never_appears() -> None:
    clock = [0.0]

    def fake_sleep(seconds: float) -> None:
        clock[0] += seconds

    with pytest.raises(release_crate.ReleaseError, match="timed out waiting"):
        release_crate.wait_for_registry(
            release_crate.Target("libtmux-core", "0.2.0-alpha.3"),
            CHECKSUM,
            timeout_seconds=5.0,
            sleep=fake_sleep,
            monotonic=lambda: clock[0],
            checksum_lookup=lambda _t: CHECKSUM,
            index_lookup=lambda _t, _c: False,
        )


def test_stage_and_idempotent_publish_and_release(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    runner = WorkspaceRunner(remote_tags={"libtmux-macros@v0.2.0-alpha.3": "abc123def456"})
    import hashlib

    macros_sha = hashlib.sha256(b"libtmux-macros-0.2.0-alpha.3").hexdigest()
    published_map = {"libtmux-macros": macros_sha}
    waits: list[str] = []

    def fake_registry_checksum(target: release_crate.Target) -> str | None:
        return published_map.get(target.package)

    def fake_wait(target: release_crate.Target, expected_sha: str) -> None:
        waits.append(target.package)
        published_map[target.package] = expected_sha

    monkeypatch.setattr(release_crate, "registry_checksum", fake_registry_checksum)
    monkeypatch.setattr(release_crate, "wait_for_registry", fake_wait)

    out1 = tmp_path / "out1"
    assert (
        release_crate.main(
            ["stage", "workspace@v0.2.0-alpha.3", "stage"],
            {"GITHUB_OUTPUT": str(out1)},
            runner,
        )
        == 0
    )
    assert "needs_publish=true\n" in out1.read_text(encoding="utf-8")
    assert "libtmux_version=0.2.0-alpha.3\n" in out1.read_text(encoding="utf-8")

    # Publish skips libtmux-macros and publishes the remaining 4 in topological order.
    assert release_crate.main(["publish", "stage"], {}, runner) == 0
    published_cmds = [cmd for cmd in runner.commands if cmd[:2] == ["cargo", "publish"]]
    assert [cmd[cmd.index("--package") + 1] for cmd in published_cmds] == [
        "libtmux-core",
        "libtmux",
        "tmux-workspace",
        "tmux-mcp",
    ]
    assert waits == [
        "libtmux-core",
        "libtmux",
        "tmux-workspace",
        "tmux-mcp",
    ]

    # Idempotent restage now reports needs_publish=false.
    out2 = tmp_path / "out2"
    runner2 = WorkspaceRunner(remote_tags={"libtmux-macros@v0.2.0-alpha.3": "abc123def456"})
    assert (
        release_crate.main(
            ["stage", "workspace@v0.2.0-alpha.3", "stage"],
            {"GITHUB_OUTPUT": str(out2)},
            runner2,
        )
        == 0
    )
    assert "needs_publish=false\n" in out2.read_text(encoding="utf-8")

    # Release pushes the 4 missing tags and creates/uploads all 5 GitHub releases.
    assert release_crate.main(["release", "stage"], {"GITHUB_REPOSITORY": "o/r"}, runner2) == 0
    pushed = [cmd[-1] for cmd in runner2.commands if cmd[:2] == ["git", "push"]]
    assert pushed == [
        "refs/tags/libtmux-core@v0.2.0-alpha.3",
        "refs/tags/libtmux@v0.2.0-alpha.3",
        "refs/tags/tmux-workspace@v0.2.0-alpha.3",
        "refs/tags/tmux-mcp@v0.2.0-alpha.3",
    ]


def test_release_refuses_tag_pointing_at_wrong_commit(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    runner = WorkspaceRunner(remote_tags={"libtmux-macros@v0.2.0-alpha.3": "wrongcommit"})
    monkeypatch.setattr(release_crate, "registry_checksum", lambda _t: None)
    assert release_crate.main(["stage", "libtmux-macros@v0.2.0-alpha.3", "stage"], {}, runner) == 0
    status = release_crate.main(["release", "stage"], {"GITHUB_REPOSITORY": "o/r"}, runner)
    assert status == 1
    assert "points to wrongcommit, not abc123def456" in capsys.readouterr().err


def test_stage_uses_workspace_package_for_multi_crate_and_single_package_for_crate_tag(
    tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(release_crate, "registry_checksum", lambda _t: None)

    runner_ws = WorkspaceRunner()
    assert release_crate.main(["stage", "workspace@v0.2.0-alpha.3", "stage-ws"], {}, runner_ws) == 0
    pkg_cmds_ws = [cmd for cmd in runner_ws.commands if cmd[:2] == ["cargo", "package"]]
    assert pkg_cmds_ws == [
        [
            "cargo",
            "package",
            "--workspace",
            "--locked",
            "--no-verify",
            "--exclude",
            "mcp-swap",
        ]
    ]

    runner_one = WorkspaceRunner()
    assert (
        release_crate.main(["stage", "libtmux-macros@v0.2.0-alpha.3", "stage-one"], {}, runner_one)
        == 0
    )
    pkg_cmds_one = [cmd for cmd in runner_one.commands if cmd[:2] == ["cargo", "package"]]
    assert pkg_cmds_one == [
        [
            "cargo",
            "package",
            "--package",
            "libtmux-macros",
            "--locked",
            "--no-verify",
        ]
    ]
