"""A release checks its tag, archive and registry entry before attaching the crate."""

from __future__ import annotations

import io
import json
import pathlib
import subprocess
from email.message import Message
from pathlib import Path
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
REPOSITORY = "libtmux/libtmux-rs"
ACTIONS_ENDPOINT = f"repos/{REPOSITORY}/actions"
HEAD = "1234567890abcdef1234567890abcdef12345678"
TRUNK_RUN = {
    "id": 304,
    "run_attempt": 2,
    "event": "push",
    "head_branch": "master",
    "head_sha": HEAD,
    "head_repository": {"full_name": REPOSITORY},
    "path": ".github/workflows/ci.yml@master",
    "status": "in_progress",
    "conclusion": None,
}
CHECK_STEP = {"name": "Run just check", "status": "completed", "conclusion": "success"}
CHECK_JOB = {
    "name": "just check",
    "status": "completed",
    "conclusion": "success",
    "steps": [CHECK_STEP],
}
RUNS_QUERY = [
    "gh",
    "api",
    f"{ACTIONS_ENDPOINT}/workflows/ci.yml/runs?event=push&branch=master&head_sha={HEAD}&per_page=100",
]
JOBS_QUERY = ["gh", "api", f"{ACTIONS_ENDPOINT}/runs/304/attempts/2/jobs?per_page=100"]


class Recorder:
    """Stands in for `subprocess.run`: answers cargo with METADATA and records the rest."""

    def __init__(
        self,
        view_status: int = 0,
        metadata_status: int = 0,
        upload_status: int = 0,
        *,
        metadata: str = METADATA,
    ) -> None:
        self.view_status = view_status
        self.metadata_status = metadata_status
        self.upload_status = upload_status
        self.metadata = metadata
        self.commands: list[list[str]] = []

    def __call__(self, command: list[str], **_: Any) -> subprocess.CompletedProcess[str]:
        self.commands.append(command)
        if command[0] == "cargo":
            return subprocess.CompletedProcess(
                command, self.metadata_status, self.metadata, "no manifest"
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


class CIRecorder:
    """Report the checked-out commit and return controlled replies to both API reads."""

    def __init__(self, runs: object, jobs: object, *, head: str = HEAD) -> None:
        self.commands: list[list[str]] = []
        self.runs = runs
        self.jobs = jobs
        self.head = head

    def __call__(self, command: list[str], **options: object) -> subprocess.CompletedProcess[str]:
        self.commands.append(command)
        if command == ["git", "rev-parse", "HEAD"]:
            return subprocess.CompletedProcess(command, 0, self.head + "\n", "")
        assert options.get("timeout") == 15
        assert command in (RUNS_QUERY, JOBS_QUERY)
        payload = self.runs if command == RUNS_QUERY else self.jobs
        if isinstance(payload, Exception):
            raise payload
        if payload is None:
            return subprocess.CompletedProcess(command, 1, "", "API not available")
        return subprocess.CompletedProcess(command, 0, json.dumps(payload), "")


def test_reuses_only_the_exact_trunk_job_even_while_other_jobs_are_running(
    tmp_path: pathlib.Path,
) -> None:
    output = tmp_path / "output"
    recorder = CIRecorder({"workflow_runs": [TRUNK_RUN]}, {"jobs": [CHECK_JOB]})
    status = release_crate.main(
        ["trunk-ci"], {"GITHUB_REPOSITORY": REPOSITORY, "GITHUB_OUTPUT": str(output)}, recorder
    )
    assert status == 0
    assert output.read_text(encoding="utf-8") == "reused=true\n"
    assert recorder.commands == [["git", "rev-parse", "HEAD"], RUNS_QUERY, JOBS_QUERY]


@pytest.mark.parametrize(
    "runs",
    [
        None,
        subprocess.TimeoutExpired("gh", 15),
        [],
        {"workflow_runs": []},
        {"workflow_runs": [TRUNK_RUN | {"head_sha": "0" * 40}]},
        {"workflow_runs": [TRUNK_RUN | {"event": "workflow_dispatch"}]},
        {"workflow_runs": [TRUNK_RUN | {"head_branch": "feature"}]},
        {"workflow_runs": [TRUNK_RUN | {"head_repository": {"full_name": "other/libtmux-rs"}}]},
        {"workflow_runs": [TRUNK_RUN | {"path": ".github/workflows/release.yml@master"}]},
        {"workflow_runs": [TRUNK_RUN | {"run_attempt": 0}]},
    ],
)
def test_missing_trunk_evidence_leaves_the_full_gate_enabled(
    runs: object,
    tmp_path: pathlib.Path,
) -> None:
    output = tmp_path / "output"
    recorder = CIRecorder(runs, {"jobs": [CHECK_JOB]})
    status = release_crate.main(
        ["trunk-ci"], {"GITHUB_REPOSITORY": REPOSITORY, "GITHUB_OUTPUT": str(output)}, recorder
    )
    assert status == 0
    assert output.read_text(encoding="utf-8") == "reused=false\n"
    assert recorder.commands == [["git", "rev-parse", "HEAD"], RUNS_QUERY]


@pytest.mark.parametrize(
    "jobs",
    [
        None,
        {"jobs": [CHECK_JOB | {"name": "required"}]},
        {"jobs": [CHECK_JOB | {"status": "in_progress"}]},
        {"jobs": [CHECK_JOB | {"conclusion": "failure"}]},
        {"jobs": [CHECK_JOB | {"steps": [CHECK_STEP | {"name": "Build"}]}]},
        {"jobs": [CHECK_JOB | {"steps": [CHECK_STEP | {"conclusion": "skipped"}]}]},
    ],
)
def test_the_job_and_the_actual_check_must_both_pass(jobs: object, tmp_path: pathlib.Path) -> None:
    output = tmp_path / "output"
    recorder = CIRecorder({"workflow_runs": [TRUNK_RUN]}, jobs)
    status = release_crate.main(
        ["trunk-ci"], {"GITHUB_REPOSITORY": REPOSITORY, "GITHUB_OUTPUT": str(output)}, recorder
    )
    assert status == 0
    assert output.read_text(encoding="utf-8") == "reused=false\n"
    assert recorder.commands[-1] == JOBS_QUERY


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


@pytest.mark.parametrize("missing", [False, True])
def test_prerequisites_check_exact_normal_and_build_workspace_versions(
    missing: bool, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def member(name: str, version: str, **data: object) -> dict[str, object]:
        return {"name": name, "version": version, "manifest_path": f"/ws/{name}/Cargo.toml", **data}

    def workspace_dep(name: str, kind: str | None, **data: object) -> dict[str, object]:
        return {"kind": kind, "path": f"/ws/{name}", **data}

    metadata = json.dumps(
        {
            "packages": [
                member(
                    "app",
                    "1.0.0",
                    dependencies=[
                        workspace_dep("runtime", None, rename="renamed_runtime", optional=True),
                        workspace_dep("runtime", "build", target="cfg(unix)"),
                        workspace_dep("builder", "build"),
                        workspace_dep("fixture", "dev"),
                        {"name": "fixture", "kind": None, "path": None},
                    ],
                ),
                member("runtime", "2.0.0-alpha.3"),
                member("builder", "3.0.0"),
                member("fixture", "4.0.0"),
            ]
        }
    )
    expected = {
        "https://crates.io/api/v1/crates/builder/3.0.0": ("builder", "3.0.0"),
        "https://crates.io/api/v1/crates/runtime/2.0.0-alpha.3": ("runtime", "2.0.0-alpha.3"),
    }
    queried: list[str] = []

    def open_registry(query: request.Request, *, timeout: int) -> RegistryResponse:
        assert timeout > 0
        queried.append(query.full_url)
        package, version = expected[query.full_url]
        if missing and package == "runtime":
            raise HTTPError(query.full_url, 404, "Not Found", Message(), None)
        response = RegistryResponse(registry_version(crate=package, num=version))
        response.url = query.full_url
        return response

    recorder = Recorder(metadata=metadata)
    monkeypatch.setattr(request, "urlopen", open_registry)
    status = release_crate.main(["prerequisites", "app@v1.0.0"], {}, recorder)
    assert recorder.commands == [
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked", "--offline"]
    ]
    assert sorted(queried) == list(expected)
    if missing:
        assert status == 1
        assert "release runtime 2.0.0-alpha.3 before app 1.0.0" in capsys.readouterr().err
    else:
        assert status == 0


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


@pytest.mark.parametrize(
    ("notes", "published", "diagnostic"),
    [
        ("## 0.2.0-alpha.1\n\nThe package notes.\n", False, ""),
        ("## Unreleased\n\nUnreleased notes.\n", False, "no changelog notes"),
        ("## 0.2.0-alpha.1\n\n", False, "no changelog notes"),
        (
            "## tmux-mcp 0.2.0-alpha.1\n\n## 0.2.0-alpha.1\nWorkspace notes.\n",
            False,
            "no changelog notes",
        ),
        (
            "## 0.2.0-alpha.1\nFirst.\n## 0.2.0-alpha.1\nSecond.",
            False,
            "duplicate changelog section",
        ),
        ("## Unreleased\n\nUnreleased notes.\n", True, ""),
    ],
    ids=["valid", "missing", "empty", "empty-crate-section", "duplicate", "retry"],
)
def test_registry_authorizes_new_publication_only_with_release_notes(
    notes: str,
    published: bool,
    diagnostic: str,
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    def lookup(query: request.Request, *, timeout: int) -> RegistryResponse:
        assert query.full_url == VERSION_URL
        assert timeout > 0
        if published:
            return RegistryResponse(registry_version())
        raise HTTPError(query.full_url, 404, "Not Found", Message(), None)

    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(
        release_crate, "__file__", str(tmp_path / "scripts/release-crate/helper.py")
    )
    monkeypatch.setattr(request, "urlopen", lookup)
    (tmp_path / "CHANGELOG.md").write_text("# Changelog\n")
    changelog = tmp_path / "crates/tmux-mcp/CHANGELOG.md"
    changelog.parent.mkdir(parents=True)
    changelog.write_text(notes)
    archive = tmp_path / "target/package/tmux-mcp-0.2.0-alpha.1.crate"
    archive.parent.mkdir(parents=True)
    archive.write_bytes(b"abc")
    output = tmp_path / "output"
    tag = "tmux-mcp@v0.2.0-alpha.1"
    recorder = Recorder(view_status=0)

    result = release_crate.main(["registry", tag], {"GITHUB_OUTPUT": str(output)}, recorder)
    report = capsys.readouterr()
    if diagnostic:
        assert result == 1
        assert not output.exists()
        assert report.out == ""
        assert diagnostic in report.err
        return
    assert result == 0
    assert output.read_text() == f"published={str(published).lower()}\n"
    if published:
        args = ["attach", tag, "tmux-mcp", "0.2.0-alpha.1", str(archive)]
        assert release_crate.main(args, {"GITHUB_REPOSITORY": "local/fixture"}, recorder) == 0
        assert recorder.commands[-1][:4] == ["gh", "release", "upload", tag]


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


def test_a_missing_release_is_created_with_the_crate() -> None:
    recorder = Recorder(view_status=1)
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "target/package/libtmux-0.1.0.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, recorder) == 0
    command = recorder.commands[-1]
    assert command[:4] == ["gh", "release", "create", "libtmux@v0.1.0"]
    assert "--prerelease" not in command
    assert command[command.index("--title") + 1] == "libtmux 0.1.0"
    assert command[command.index("--notes") + 1] == ("No entries for `libtmux`.")
    assert command[-2:] == ["--verify-tag", "target/package/libtmux-0.1.0.crate"]


def test_a_prerelease_version_makes_a_prerelease() -> None:
    target = release_crate.Target("tmux-mcp", "0.2.0-alpha.1")
    command = release_crate.release_commands(
        "tmux-mcp@v0.2.0-alpha.1", target, "c.crate", "o/r", exists=False
    )
    assert "--prerelease" in command
    assert "### Added" in command[command.index("--notes") + 1]


def test_the_upload_status_is_the_commands() -> None:
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "c.crate"]
    assert release_crate.main(args, {"GITHUB_REPOSITORY": "o/r"}, Recorder(upload_status=3)) == 3


def test_attach_needs_the_repository(capsys: pytest.CaptureFixture[str]) -> None:
    args = ["attach", "libtmux@v0.1.0", "libtmux", "0.1.0", "c.crate"]
    assert release_crate.main(args, {}, Recorder()) == 1
    assert "GITHUB_REPOSITORY is not set" in capsys.readouterr().err


@pytest.mark.parametrize("argv", [[], ["target"], ["attach", "a"], ["publish", "x"]])
def test_other_arguments_are_a_usage_error(argv: list[str]) -> None:
    assert release_crate.main(argv, {}, Recorder()) == 2


def test_a_new_release_carries_the_exact_package_changelog_section() -> None:
    target = release_crate.Target("libtmux", "0.2.0-alpha.1")
    args = release_crate.release_commands(
        "libtmux@v0.2.0-alpha.1", target, "c.crate", "o/r", exists=False
    )
    path = Path(__file__).resolve().parents[3] / "crates/libtmux/CHANGELOG.md"
    section = (
        path.read_text().split("## 0.2.0-alpha.1 - 2026-11-29\n", 1)[1].split("\n## ", 1)[0].strip()
    )
    assert args[args.index("--notes") + 1] == section


def test_fenced_headings_stay_in_their_release() -> None:
    sections = release_crate.changelog_sections(
        "## 1.0.0 - today\n\n```text\n## demo\n```\n\n## older\nold"
    )
    assert sections["1.0.0"] == "```text\n## demo\n```"
    with pytest.raises(release_crate.ReleaseError, match="duplicate"):
        release_crate.changelog_sections("## 1.0.0\n## 1.0.0\n")


def test_historical_mcp_release_uses_its_own_version() -> None:
    target = release_crate.Target("tmux-mcp", "0.1.0-alpha.18")
    path = Path(__file__).resolve().parents[3] / "crates/tmux-mcp/CHANGELOG.md"
    assert (
        release_crate.release_notes(target)
        == release_crate.changelog_sections(path.read_text())["0.1.0-alpha.17"]
    )
    with pytest.raises(release_crate.ReleaseError, match="no changelog notes"):
        release_crate.release_notes(release_crate.Target("libtmux", "99.0.0"))


def test_prefixed_crate_release_wins_over_a_workspace_section_for_the_same_version() -> None:
    notes = release_crate.release_notes(release_crate.Target("tmux-mcp", "0.1.0-alpha.4"))
    assert notes.startswith("That crate alone.")


def test_indented_fences_keep_heading_shaped_content_in_the_body() -> None:
    text = "## 1.2.3\n  ~~~text\n## sample\n  ~~~\n## other\nafter"
    assert release_crate.changelog_sections(text)["1.2.3"] == "~~~text\n## sample\n  ~~~"


def test_an_independent_version_on_a_shared_summary_line() -> None:
    target = release_crate.Target("tmux-mcp", "0.1.0-alpha.5")
    assert release_crate.release_notes(target) == "No entries for `tmux-mcp`."
