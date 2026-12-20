"""Tests that hold the CI workflow and the documents about it to the manifest.

The workflow takes its tmux lanes from the plan, which reads
`.github/ci-matrix.txt`, so nothing here compares a list in one file with a
list in another. What is checked is that no second list has grown back, that
every job is behind the one required check, that no step calls `apt-get`
without the shared apt-get action, that the shared actions are pinned to a
full commit, and that the documents state the range the
manifest tests.
"""

from __future__ import annotations

import os
import pathlib
import re
import subprocess

import ci_plan
import pytest
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / ".github" / "workflows"
ACTIONS = ROOT / ".github" / "actions"

CI = (WORKFLOWS / "ci.yml").read_text(encoding="utf-8")
JOB = re.compile(r"^  ([a-z][a-z-]*):\s*$", re.MULTILINE)
RELEASE = re.compile(r"\b\d+\.\d+[a-z]?\b")
TMATE = "mxschmitt/action-tmate@"
# `apt` or `apt-get` in command position, past `sudo` and `VAR=value` prefixes.
# An `apt-get` action in a `uses:` line is not a `run` line, so it never matches.
RAW_APT = re.compile(
    r"(?:^|[;&|(`]|\b(?:then|do|else)\b)\s*"
    r"(?:\w+=\S*\s+)*(?:sudo\s+(?:-\S+\s+)*)?(?:\w+=\S*\s+)*apt(?:-get)?(?=\s|$)"
)


def job_ids(text: str) -> list[str]:
    _, _, jobs = text.partition("\njobs:\n")
    return JOB.findall(jobs)


def job_section(text: str, name: str) -> str:
    _, _, jobs = text.partition("\njobs:\n")
    headings = list(JOB.finditer(jobs))
    for index, heading in enumerate(headings):
        if heading.group(1) == name:
            end = headings[index + 1].start() if index + 1 < len(headings) else len(jobs)
            return jobs[heading.start() : end]
    raise AssertionError(f"ci.yml has no {name} job")


def run_scripts(doc: object, path: str) -> list[tuple[str, str]]:
    """Return a location and the `run` script of every step in a workflow or action."""
    if not isinstance(doc, dict):
        return []
    found = []
    for job, body in (doc.get("jobs") or {}).items():
        for number, step in enumerate(body.get("steps") or [], 1):
            if "run" in step:
                label = step.get("name") or f"#{number}"
                found.append((f"{path}: job {job}, step {label}", step["run"]))
    for number, step in enumerate((doc.get("runs") or {}).get("steps") or [], 1):
        if "run" in step:
            label = step.get("name") or f"#{number}"
            found.append((f"{path}: step {label}", step["run"]))
    return found


def raw_apt_calls(doc: object, path: str) -> list[str]:
    """Describe each `run` line that calls `apt` or `apt-get` directly."""
    found = []
    for where, script in run_scripts(doc, path):
        for line in script.splitlines():
            if not line.lstrip().startswith("#") and RAW_APT.search(line):
                found.append(
                    f"{where} runs `{line.strip()}` directly; "
                    "use the shared libtmux/.github apt-get action"
                )
    return found


def test_the_compatibility_matrix_comes_from_the_plan() -> None:
    compat = job_section(CI, "compat")
    assert "include: ${{ fromJSON(needs.plan.outputs.lanes) }}" in compat
    assert "runs-on: ${{ needs.plan.outputs.os }}" in compat
    assert re.search(r"^\s+(?:lane|tmux-version|tag)s?:\s*\[", CI, re.MULTILINE) is None, (
        "ci.yml lists tmux versions inline; they belong in .github/ci-matrix.txt"
    )


def test_the_compatibility_job_runs_the_lane_the_plan_gave_it() -> None:
    compat = job_section(CI, "compat")
    assert "LIBTMUX_COMPAT_LANES: ${{ matrix.lane }}" in compat
    assert "just compat" in compat


@pytest.mark.parametrize("name", ci_plan.PERIODIC_JOBS)
def test_the_periodic_jobs_run_when_the_plan_says_so(name: str) -> None:
    section = job_section(CI, name)
    assert "needs: plan" in section
    assert "if: needs.plan.outputs.periodic == 'true'" in section


def test_stack_skips_follow_the_plan_that_checks_results() -> None:
    plan = job_section(CI, "plan")
    assert "fetch-depth: 2" in plan
    assert "skip: ${{ steps.plan.outputs.skip }}" in plan
    for job in ("compat", "api", "python-bridge"):
        section = job_section(CI, job)
        assert "needs: plan" in section
        assert "if: ${{ !contains(fromJSON(needs.plan.outputs.skip), '" + job + "') }}" in section
    for job in ("verify", "native-clients"):
        assert "needs.plan.outputs.skip" not in job_section(CI, job)


def test_inputs_reach_the_plan_only_through_the_environment() -> None:
    for line in CI.splitlines():
        if "${{ inputs." in line:
            assert line.strip().startswith("INPUT_"), (
                f"an input reaches the workflow outside an INPUT_ entry: {line.strip()}"
            )


def test_the_weekly_schedule_stays_the_only_one() -> None:
    assert len(re.findall(r"^\s+- cron:", CI, re.MULTILINE)) == 1


def test_a_dispatch_takes_the_documented_inputs() -> None:
    _, _, after = CI.partition("  workflow_dispatch:\n    inputs:\n")
    block = after.split("\n  # Scheduled weekly", 1)[0]
    names = re.findall(r"^      ([a-z-]+):\s*$", block, re.MULTILINE)
    assert names == ["scope", "tmux-ref", "rust-toolchain", "os", "tmate"]


def test_a_release_does_not_wait_on_the_narrowed_lanes() -> None:
    release = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")
    assert "ci.yml" not in release
    assert "ci-matrix" not in release


def test_a_dispatch_adds_its_run_id_to_the_group() -> None:
    match = re.search(r"^concurrency:\n  group: (.+)$", CI, re.MULTILINE)
    assert match is not None
    assert "workflow_dispatch" in match.group(1)
    assert "github.run_id" in match.group(1)


def test_the_required_job_waits_for_every_other_job() -> None:
    section = job_section(CI, "required")
    needs = re.search(r"^    needs: \[([^\]]+)\]", section, re.MULTILINE)
    assert needs is not None
    waits = sorted(entry.strip() for entry in needs.group(1).split(","))
    others = sorted(name for name in job_ids(CI) if name != "required")
    assert waits == others
    assert "if: ${{ always() }}" in section
    assert "ALLOW_SKIPPED: ${{ needs.plan.outputs.skip }}" in section


def test_off_is_quoted_in_the_options_and_the_default() -> None:
    # GitHub reads a bare `off` as false. A default that is not one of the
    # options refuses every dispatch that sets nothing.
    assert "options: ['off', before-tests, on-failure]" in CI
    assert re.search(r"(?m)^        default: ['\"]off['\"]$", CI)


def test_tmate_is_pinned_limited_and_confined_to_the_compatibility_job() -> None:
    uses = CI.count(TMATE)
    assert uses > 0
    assert len(re.findall(TMATE + r"[0-9a-f]{40}\b", CI)) == uses
    assert CI.count("limit-access-to-actor: true") == uses
    compat = job_section(CI, "compat")
    assert compat.count(TMATE) == uses
    assert "timeout-minutes:" in compat


@pytest.mark.parametrize(
    "path",
    [path for path in sorted(WORKFLOWS.glob("*.yml")) if path.name != "ci.yml"],
    ids=lambda path: path.name,
)
def test_no_other_workflow_opens_a_session(path: pathlib.Path) -> None:
    assert "action-tmate" not in path.read_text(encoding="utf-8")


def test_no_step_calls_apt_without_the_wrapper() -> None:
    paths = sorted(WORKFLOWS.glob("*.yml")) + sorted(ACTIONS.glob("*/action.yml"))
    assert WORKFLOWS / "ci.yml" in paths
    found = []
    for path in paths:
        doc = yaml.safe_load(path.read_text(encoding="utf-8"))
        found += raw_apt_calls(doc, path.relative_to(ROOT).as_posix())
    assert found == []


def test_a_raw_apt_get_is_named_with_its_fix() -> None:
    doc = yaml.safe_load(
        """
jobs:
  build:
    steps:
      - name: Install tmux
        run: |
          # sudo apt-get update is only mentioned here
          sudo apt-get update
          echo done
"""
    )
    assert raw_apt_calls(doc, "ci.yml") == [
        (
            "ci.yml: job build, step Install tmux runs `sudo apt-get update` "
            "directly; use the shared libtmux/.github apt-get action"
        )
    ]


def test_the_shared_action_passes() -> None:
    doc = yaml.safe_load(
        """
jobs:
  build:
    steps:
      - uses: libtmux/.github/actions/apt-get@30f81842b1e639ea4e25f93f1f2543504178e228
        with:
          update: "true"
          args: install --yes tmux
"""
    )
    assert raw_apt_calls(doc, "ci.yml") == []


def test_the_shared_actions_are_pinned_to_a_full_commit() -> None:
    pattern = re.compile(r"uses:\s*(libtmux/\.github/\S+)@(\S+)")
    found = [
        (path.name, action, ref)
        for path in sorted(WORKFLOWS.glob("*.yml"))
        for action, ref in pattern.findall(path.read_text(encoding="utf-8"))
    ]
    assert found, "no workflow uses a shared action"
    unpinned = [
        f"{name}: {action}@{ref}"
        for name, action, ref in found
        if not re.fullmatch(r"[0-9a-f]{40}", ref)
    ]
    assert unpinned == []


@pytest.mark.parametrize(
    "call",
    [
        "apt update",
        "sudo -E apt-get install -y tmux",
        "sudo DEBIAN_FRONTEND=noninteractive apt-get install -y tmux",
        "test -x /usr/bin/tmux || sudo apt-get install -y tmux",
    ],
)
def test_every_spelling_of_a_raw_call_is_caught(call: str) -> None:
    action = {"runs": {"steps": [{"run": call}]}}
    assert raw_apt_calls(action, "action.yml") == [
        (
            f"action.yml: step #1 runs `{call}` directly; "
            "use the shared libtmux/.github apt-get action"
        )
    ]


def test_a_python_file_is_executable_exactly_when_it_has_a_shebang() -> None:
    # ruff's EXE001 and EXE002 check this, but not under WSL, so a contributor
    # there would only learn of a wrong mode from CI.
    paths = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--", "*.py"],
        cwd=ROOT,
    )
    files = [ROOT / os.fsdecode(name) for name in paths.split(b"\0") if name]
    files = [path for path in files if path.is_file()]
    assert len(files) > 20
    wrong = []
    for path in files:
        has_shebang = path.read_text(encoding="utf-8").startswith("#!")
        is_executable = bool(path.stat().st_mode & 0o111)
        if has_shebang != is_executable:
            wrong.append(path.relative_to(ROOT).as_posix())
    assert wrong == []


LANES = ci_plan.parse_manifest((ROOT / ".github" / "ci-matrix.txt").read_text(encoding="utf-8"))


def tags(*kinds: str) -> set[str]:
    return {lane.tag for lane in LANES if lane.kind in kinds}


def test_the_readme_states_the_floor_the_manifest_tests() -> None:
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    start = readme.index("- **tmux ")
    bullet = readme[start : readme.index("\n- **", start + 1)]
    named = RELEASE.findall(bullet)
    supported = [lane.tag for lane in LANES if lane.kind == "supported"]
    assert named[:1] == supported[:1], "the floor is the oldest lane"
    assert set(named) <= set(supported)


def test_contributing_states_every_release_the_manifest_builds() -> None:
    text = (ROOT / ".github" / "CONTRIBUTING.md").read_text(encoding="utf-8")
    start = text.index("\n## Compatibility\n")
    end = text.find("\n## ", start + 1)
    section = text[start:] if end == -1 else text[start:end]
    bold = " ".join(re.findall(r"\*\*([^*]+)\*\*", section))
    assert set(RELEASE.findall(bold)) == tags("supported", "witness", "refused")


def test_ci_uses_the_reusable_verify_workflow_for_the_check_rollup() -> None:
    assert (WORKFLOWS / "verify.yml").is_file()
    ci = yaml.safe_load(CI)
    assert ci["jobs"]["verify"]["uses"] == "./.github/workflows/verify.yml"
    assert ci["jobs"]["check"]["needs"] == ["verify"]


def test_docs_installed_examples_has_no_polling_sleep_loop() -> None:
    docs = yaml.safe_load((WORKFLOWS / "docs.yml").read_text(encoding="utf-8"))
    for step in docs["jobs"]["installed-examples"]["steps"]:
        script = step.get("run", "")
        assert "sleep " not in script


def test_binaries_workflow_skips_dependabot_pull_requests() -> None:
    binaries = yaml.safe_load((WORKFLOWS / "binaries.yml").read_text(encoding="utf-8"))
    condition = str(binaries["jobs"]["build"].get("if", ""))
    assert "dependabot[bot]" in condition
    assert "pull_request" in condition


def test_binaries_workflow_runs_on_workspace_crate_changes() -> None:
    binaries = yaml.safe_load((WORKFLOWS / "binaries.yml").read_text(encoding="utf-8"))
    # PyYAML parses the YAML `on:` key as boolean True.
    triggers = binaries.get("on", binaries.get(True, {}))
    paths = set(triggers["pull_request"]["paths"])
    assert "crates/**" in paths
    assert "Cargo.toml" in paths


def test_binaries_upload_filters_artifacts_by_package_and_version() -> None:
    binaries = yaml.safe_load((WORKFLOWS / "binaries.yml").read_text(encoding="utf-8"))
    download = binaries["jobs"]["upload"]["steps"][0]
    pattern = download["with"]["pattern"]
    assert "inputs.package" in pattern
    assert "inputs.version" in pattern


def test_release_workflow_verifies_once_and_publishes_multi_crate() -> None:
    release = yaml.safe_load((WORKFLOWS / "release.yml").read_text(encoding="utf-8"))
    jobs = release["jobs"]
    assert jobs["verify"]["uses"] == "./.github/workflows/verify.yml"
    assert jobs["verify"]["needs"] == "plan"
    assert jobs["verify"]["with"]["features-scope"] == "full"
    assert jobs["verify"]["permissions"] == {"contents": "read"}
    assert jobs["publish"]["needs"] == ["plan", "verify"]
    assert jobs["publish"]["environment"] == "release"
    assert jobs["binaries-workspace"]["uses"] == "./.github/workflows/binaries.yml"
    assert jobs["binaries-workspace"]["with"]["package"] == "tmux-workspace"
    assert jobs["binaries-mcp"]["uses"] == "./.github/workflows/binaries.yml"
    assert jobs["binaries-mcp"]["with"]["package"] == "tmux-mcp"


def test_a_workspace_release_dispatches_the_libtmux_docs() -> None:
    release = yaml.safe_load((WORKFLOWS / "release.yml").read_text(encoding="utf-8"))
    jobs = release["jobs"]
    assert jobs["publish"]["outputs"]["libtmux_version"] == (
        "${{ steps.stage.outputs.libtmux_version }}"
    )
    docs = jobs["docs"]
    assert docs["needs"] == "publish"
    assert docs["permissions"] == {"actions": "write"}
    assert "startsWith(github.ref_name, 'workspace@')" in docs["if"]
    assert "needs.publish.outputs.libtmux_version != ''" in docs["if"]
    docs_workflow = yaml.safe_load((WORKFLOWS / "docs.yml").read_text(encoding="utf-8"))
    inputs = docs_workflow[True]["workflow_dispatch"]["inputs"]
    for name in ("source-ref", "version", "version-kind", "is-default", "resolves-to", "publish"):
        assert name in inputs


@pytest.mark.parametrize(
    ("version", "tags", "expected"),
    [
        ("0.4.9", ["0.4.8", "0.4.9"], [["v0.4.9", "tag", "true", ""]]),
        ("0.4.10", ["0.4.9", "0.4.10"], [["v0.4.10", "tag", "true", ""]]),
        ("0.3.2", ["0.4.8", "0.3.2"], [["v0.3.2", "tag", "false", ""]]),
        ("0.4.9", ["0.4.9", "0.5.0-rc.1"], [["v0.4.9", "tag", "true", ""]]),
        ("0.4.9", ["0.4.8"], [["v0.4.9", "tag", "true", ""]]),
        (
            "0.5.0-alpha.1",
            ["0.4.8", "0.5.0-alpha.1"],
            [["v0.5.0-alpha.1", "tag", "false", ""], ["next", "alias", "", "v0.5.0-alpha.1"]],
        ),
    ],
)
def test_the_docs_dispatch_follows_the_pushed_tag_policy(
    tmp_path: pathlib.Path, version: str, tags: list[str], expected: list[list[str]]
) -> None:
    release = yaml.safe_load((WORKFLOWS / "release.yml").read_text(encoding="utf-8"))
    script = release["jobs"]["docs"]["steps"][0]["run"]
    listing = "".join(f"0\trefs/tags/libtmux@v{tag}\n" for tag in tags)
    (tmp_path / "git").write_text(f"#!/bin/sh\nprintf '{listing}'\n", encoding="utf-8")
    (tmp_path / "gh").write_text('#!/bin/sh\necho "$@" >> "$GH_LOG"\n', encoding="utf-8")
    for stub in ("git", "gh"):
        (tmp_path / stub).chmod(0o755)
    log = tmp_path / "gh.log"
    env = {
        "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
        "GH_LOG": str(log),
        "GH_REPO": "o/r",
        "BRANCH": "master",
        "VERSION": f"v{version}",
    }
    subprocess.run(["bash", "-c", script], env=env, check=True)
    dispatched = []
    for line in log.read_text(encoding="utf-8").splitlines():
        fields = dict(arg.split("=", 1) for arg in line.split() if "=" in arg)
        assert line.startswith(
            f"workflow run docs.yml --ref master -f source-ref=libtmux@v{version}"
        )
        assert fields["publish"] == "true"
        dispatched.append(
            [
                fields["version"],
                fields["version-kind"],
                fields.get("is-default", ""),
                fields.get("resolves-to", ""),
            ]
        )
    assert dispatched == expected
