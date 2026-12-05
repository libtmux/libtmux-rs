#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Verify a release tag and its dependencies, then attach the packaged crate.

    release_crate.py prerequisites TAG
    release_crate.py trunk-ci
    release_crate.py target TAG
    release_crate.py registry TAG
    release_crate.py attach TAG PACKAGE VERSION CRATE_FILE

A release tag names one crate, `<crate>@v<version>`. `target` splits the tag at
its last `@v`, refuses it unless the workspace has a member of that name with
that version, and appends `package`, `version` and `crate_file`
(`target/package/<package>-<version>.crate`) to $GITHUB_OUTPUT. A tag is an
assertion about the tree, and a tag naming a version the manifest does not
carry would otherwise publish whatever the manifest says.

`prerequisites` checks the exact versions of the tagged crate's direct
workspace dependencies on crates.io before any build.

`trunk-ci` writes `reused=true` when the checked-out commit already passed
`just check` in a push to master. An unavailable check writes `reused=false`.

`registry` checks the staged archive against any existing crates.io entry for
the tagged version. It writes `published=true` if the SHA-256 checksums match,
and `published=false` if the version is absent and the matching changelog
section has notes. A checksum conflict or failed lookup stops the release.

`attach` uploads the crate to the GitHub release of the tag, and creates the
release first when it does not exist. It is idempotent, because a dispatch
exists to retry a publish that failed partway, and a release made by the first
attempt must not stop the second. A version with a `-` suffix is a semver
prerelease; a final version gets an ordinary release. It needs `gh`, GH_TOKEN
and GITHUB_REPOSITORY.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import subprocess
import sys
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from http import HTTPStatus
from http.client import HTTPException
from pathlib import Path
from urllib import request
from urllib.error import HTTPError
from urllib.parse import quote

Run = Callable[..., subprocess.CompletedProcess[str]]


class ReleaseError(Exception):
    """The tag or the release cannot be used."""


@dataclass(frozen=True)
class Target:
    package: str
    version: str

    @property
    def crate_file(self) -> str:
        return f"target/package/{self.package}-{self.version}.crate"


def parse_tag(tag: str) -> Target:
    """Split `<crate>@v<version>` at its last `@v`.

    >>> parse_tag("libtmux@v0.1.0")
    Target(package='libtmux', version='0.1.0')
    """
    package, separator, version = tag.rpartition("@v")
    if not separator:
        raise ReleaseError(f"tag {tag} is not <crate>@v<version>")
    return Target(package, version)


def check_manifest(target: Target, metadata: str) -> None:
    """Refuse a tag whose crate is not a workspace member at the tagged version."""
    versions = [
        member["version"]
        for member in json.loads(metadata)["packages"]
        if member["name"] == target.package
    ]
    if not versions:
        raise ReleaseError(f"no workspace member is called {target.package}")
    if versions[0] != target.version:
        raise ReleaseError(
            f"{target.package} is {versions[0]} in the manifest, but the tag says {target.version}"
        )


def changelog_sections(text: str) -> dict[str, str]:
    """Read second-level release headings and retain their Markdown bodies."""
    sections: dict[str, list[str]] = {}
    current: list[str] = []
    fence = ""
    for line in text.splitlines():
        marker = re.sub(r"^ {0,3}", "", line, count=1)
        if fence:
            if re.fullmatch(rf"{re.escape(fence[0])}{{{len(fence)},}}[ \t]*", marker):
                fence = ""
        elif match := re.match(r"^(`{3,}|~{3,})", marker):
            fence = match[1]
        elif line.startswith("## "):
            heading = line[3:].split(" - ", 1)[0]
            if heading in sections:
                raise ReleaseError(f"duplicate changelog section {heading}")
            current = []
            sections[heading] = current
            continue
        current.append(line)
    return {version: "\n".join(lines).strip() for version, lines in sections.items()}


def release_notes(target: Target) -> str:
    """Select the crate's release notes, including historical independent crate versions."""
    root = Path(__file__).resolve().parents[2]
    changelog = root / "crates" / target.package / "CHANGELOG.md"
    sections = changelog_sections(changelog.read_text())
    heading = f"{target.package} {target.version}"
    if heading not in sections:
        heading = target.version
        overview = changelog_sections((root / "CHANGELOG.md").read_text())
        for group_version, body in overview.items():
            if re.search(
                rf"(?:^|; )`{re.escape(target.package)}` is {re.escape(target.version)}[.,](?:\s|$)",
                body,
                re.MULTILINE,
            ):
                heading = group_version
                break
    notes = sections.get(heading)
    if not notes:
        raise ReleaseError(f"no changelog notes for {target.package} {target.version}")
    return notes


def release_commands(
    tag: str, target: Target, crate_file: str, repository: str, exists: bool
) -> list[str]:
    """The `gh release` command that attaches the crate, as an argument list."""
    if exists:
        return ["gh", "release", "upload", tag, crate_file, "--repo", repository, "--clobber"]
    notes = release_notes(target)
    flags = ["--prerelease"] if "-" in target.version else []
    return [
        "gh",
        "release",
        "create",
        tag,
        "--repo",
        repository,
        "--title",
        f"{target.package} {target.version}",
        "--notes",
        notes,
        *flags,
        "--verify-tag",
        crate_file,
    ]


def resolve(tag: str, run: Run) -> tuple[Target, str]:
    target = parse_tag(tag)
    result = run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked", "--offline"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise ReleaseError(f"cargo metadata failed: {result.stderr.strip()}")
    check_manifest(target, result.stdout)
    return target, result.stdout


def check_prerequisites(target: Target, metadata: str) -> None:
    """Require the tagged member's normal and build workspace dependencies to be published."""
    members = json.loads(metadata)["packages"]
    by_path = {
        str(Path(member["manifest_path"]).parent): Target(member["name"], member["version"])
        for member in members
    }
    package = next(member for member in members if member["name"] == target.package)
    dependencies = {
        by_path[dependency["path"]]
        for dependency in package["dependencies"]
        if dependency.get("kind") != "dev" and dependency.get("path") in by_path
    }
    for dependency in sorted(dependencies, key=lambda item: item.package):
        if registry_checksum(dependency) is None:
            raise ReleaseError(
                f"release {dependency.package} {dependency.version} before "
                f"{target.package} {target.version}"
            )


def records(value: object) -> list[dict[str, object]]:
    if not isinstance(value, list):
        return []
    return [entry for entry in value if isinstance(entry, dict)]


def actions_records(run: Run, endpoint: str, field: str) -> list[dict[str, object]]:
    try:
        result = run(
            ["gh", "api", endpoint], capture_output=True, text=True, check=False, timeout=15
        )
        if result.returncode != 0:
            return []
        payload = json.loads(result.stdout)
    except (OSError, ValueError, subprocess.SubprocessError):
        return []
    return records(payload.get(field)) if isinstance(payload, dict) else []


def completed_success(record: dict[str, object]) -> bool:
    return record.get("status") == "completed" and record.get("conclusion") == "success"


def trunk_ci_passed(repository: str, run: Run) -> bool:
    """Check the canonical CI job for this checkout, independent of other lanes."""
    if not repository:
        return False
    try:
        checkout = run(
            ["git", "rev-parse", "HEAD"], capture_output=True, text=True, check=False, timeout=15
        )
    except (OSError, ValueError, subprocess.SubprocessError):
        return False
    commit = checkout.stdout.strip()
    if checkout.returncode != 0 or not re.fullmatch(r"[0-9a-f]{40}", commit):
        return False

    actions = f"repos/{repository}/actions"
    runs = actions_records(
        run,
        f"{actions}/workflows/ci.yml/runs?event=push&branch=master&head_sha={commit}&per_page=100",
        "workflow_runs",
    )
    for entry in runs:
        source = entry.get("head_repository")
        path = entry.get("path")
        run_id, attempt = entry.get("id"), entry.get("run_attempt")
        if (
            entry.get("event") != "push"
            or entry.get("head_branch") != "master"
            or entry.get("head_sha") != commit
            or not isinstance(source, dict)
            or source.get("full_name") != repository
            or not isinstance(path, str)
            or path.partition("@")[0] != ".github/workflows/ci.yml"
            or type(run_id) is not int
            or run_id < 1
            or type(attempt) is not int
            or attempt < 1
        ):
            continue
        jobs = actions_records(
            run, f"{actions}/runs/{run_id}/attempts/{attempt}/jobs?per_page=100", "jobs"
        )
        for job in jobs:
            if (
                job.get("name") == "just check"
                and completed_success(job)
                and any(
                    step.get("name") == "Run just check" and completed_success(step)
                    for step in records(job.get("steps"))
                )
            ):
                return True
    return False


def registry_checksum(target: Target) -> str | None:
    """Fetch the checksum for the exact version from crates.io."""
    name = quote(target.package, safe="")
    number = quote(target.version, safe="")
    url = f"https://crates.io/api/v1/crates/{name}/{number}"
    release = f"{target.package} {target.version}"
    invalid = f"invalid crates.io response for {release}"
    query = request.Request(
        url,
        headers={
            "User-Agent": "libtmux-rs release (https://github.com/libtmux/libtmux-rs)",
            "Cache-Control": "no-cache",
            "Accept": "application/json",
        },
    )
    try:
        with request.urlopen(query, timeout=15) as response:
            if response.status != HTTPStatus.OK or response.url != url:
                raise ReleaseError(invalid)
            payload = json.load(response)
    except HTTPError as error:
        error.close()
        if error.code == HTTPStatus.NOT_FOUND and error.url == url:
            return None
        raise ReleaseError(f"could not read crates.io for {release} (HTTP {error.code})") from error
    except (OSError, HTTPException) as error:
        raise ReleaseError(f"could not read crates.io for {release} ({error})") from error
    except ValueError as error:
        raise ReleaseError(invalid) from error

    version = payload.get("version") if isinstance(payload, dict) else None
    if (
        not isinstance(version, dict)
        or version.get("crate") != target.package
        or version.get("num") != target.version
    ):
        raise ReleaseError(invalid)
    checksum = version.get("checksum")
    yanked = version.get("yanked")
    if not isinstance(checksum, str) or not re.fullmatch(r"[0-9a-fA-F]{64}", checksum):
        raise ReleaseError(invalid)
    if not isinstance(yanked, bool):
        raise ReleaseError(invalid)
    if yanked:
        raise ReleaseError(f"{release} is yanked on crates.io")
    return checksum.lower()


def registry_matches(target: Target) -> bool:
    """Check the staged archive against the exact published version, if present."""
    try:
        with open(target.crate_file, "rb") as archive:
            staged_checksum = hashlib.file_digest(archive, "sha256").hexdigest()
    except OSError as error:
        raise ReleaseError(f"could not read staged crate {target.crate_file} ({error})") from error
    published_checksum = registry_checksum(target)
    if published_checksum is None:
        return False
    if staged_checksum != published_checksum:
        raise ReleaseError(
            f"checksum differs for {target.package} {target.version} "
            f"(crates.io {published_checksum}, staged {staged_checksum})"
        )
    return True


def attach(args: Sequence[str], environ: Mapping[str, str], run: Run) -> int:
    tag, package, version, crate_file = args
    repository = environ.get("GITHUB_REPOSITORY", "")
    if not repository:
        raise ReleaseError("GITHUB_REPOSITORY is not set")
    exists = (
        run(
            ["gh", "release", "view", tag, "--repo", repository],
            capture_output=True,
            text=True,
            check=False,
        ).returncode
        == 0
    )
    command = release_commands(tag, Target(package, version), crate_file, repository, exists)
    return run(command, check=False).returncode


def write_outputs(lines: str, environ: Mapping[str, str]) -> None:
    destination = environ.get("GITHUB_OUTPUT")
    if destination:
        with open(destination, "a", encoding="utf-8") as output:
            output.write(lines)
    sys.stdout.write(lines)


def main(argv: Sequence[str], environ: Mapping[str, str], run: Run = subprocess.run) -> int:
    try:
        if list(argv) == ["trunk-ci"]:
            reused = trunk_ci_passed(environ.get("GITHUB_REPOSITORY", ""), run)
            write_outputs(f"reused={str(reused).lower()}\n", environ)
            return 0
        if len(argv) == 2 and argv[0] in {"prerequisites", "target", "registry"}:
            target, metadata = resolve(argv[1], run)
            if argv[0] == "prerequisites":
                check_prerequisites(target, metadata)
                return 0
            if argv[0] == "target":
                lines = f"package={target.package}\nversion={target.version}\ncrate_file={target.crate_file}\n"
            else:
                published = registry_matches(target)
                if not published:
                    release_notes(target)
                lines = f"published={str(published).lower()}\n"
            write_outputs(lines, environ)
            return 0
        if len(argv) == 5 and argv[0] == "attach":
            return attach(argv[1:], environ, run)
    except ReleaseError as error:
        sys.stderr.write(f"::error::release-crate: {error}\n")
        return 1
    sys.stderr.write(
        "usage: release_crate.py prerequisites TAG\n"
        "       release_crate.py trunk-ci\n"
        "       release_crate.py target TAG\n"
        "       release_crate.py registry TAG\n"
        "       release_crate.py attach TAG PACKAGE VERSION CRATE_FILE\n"
    )
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], os.environ))
