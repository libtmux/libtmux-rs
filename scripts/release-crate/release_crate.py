#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Resolve release plans, check crates.io, publish crates, and attach releases.

    release_crate.py target TAG
    release_crate.py registry TAG
    release_crate.py attach TAG PACKAGE VERSION CRATE_FILE
    release_crate.py plan TAG
    release_crate.py stage TAG [STAGE_DIR]
    release_crate.py publish [STAGE_DIR]
    release_crate.py release [STAGE_DIR]

A release tag names either a single crate (`<crate>@v<version>`) or the entire
publishable workspace (`workspace@v<version>`). Single-crate subcommands
(`target`, `registry`, `attach`) remain supported alongside the workspace
pipeline (`plan`, `stage`, `publish`, `release`), which orders publishable
workspace crates topologically, verifies registry state before publishing, waits
for crates.io index visibility between dependent crates, ensures per-crate
tags, and creates or updates each crate's GitHub release idempotently.
"""

from __future__ import annotations

import hashlib
import heapq
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time
from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
from http import HTTPStatus
from http.client import HTTPException
from typing import Any
from urllib import request
from urllib.error import HTTPError
from urllib.parse import quote, urljoin

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "check-changelogs"))
from check_changelogs import release_summary

Run = Callable[..., subprocess.CompletedProcess[str]]

DEFAULT_STAGE_DIR = "target/release-crates"
CANONICAL_ORDER = (
    "libtmux-macros",
    "libtmux-core",
    "libtmux",
    "tmux-workspace",
    "tmux-mcp",
)
RETRY_DELAYS_SECONDS = (2.0, 3.0, 5.0)


class ReleaseError(Exception):
    """The tag or the release cannot be used."""


@dataclass(frozen=True)
class Target:
    package: str
    version: str

    @property
    def tag(self) -> str:
        return f"{self.package}@v{self.version}"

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


def is_publishable(package: Mapping[str, Any]) -> bool:
    """Return True unless the crate sets `publish = false` (`publish == []`)."""
    publish = package.get("publish")
    return publish is None or (isinstance(publish, list) and len(publish) > 0)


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


def workspace_metadata(run: Run) -> dict[str, Any]:
    """Read `cargo metadata --format-version 1 --no-deps` as parsed JSON."""
    result = run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode != 0:
        raise ReleaseError(f"cargo metadata failed: {result.stderr.strip()}")
    try:
        parsed = json.loads(result.stdout)
    except ValueError as error:
        raise ReleaseError(f"cargo metadata returned invalid JSON: {error}") from error
    if not isinstance(parsed, dict) or not isinstance(parsed.get("packages"), list):
        raise ReleaseError("cargo metadata returned unexpected payload")
    return parsed


def _canonical_rank(name: str) -> tuple[int, str]:
    try:
        return (CANONICAL_ORDER.index(name), name)
    except ValueError:
        return (len(CANONICAL_ORDER), name)


def topological_order(packages: Sequence[Mapping[str, Any]]) -> list[Mapping[str, Any]]:
    """Order publishable workspace crates leaves-first using non-dev workspace deps."""
    publishable = {str(pkg["name"]): pkg for pkg in packages if is_publishable(pkg)}
    in_degree: dict[str, int] = dict.fromkeys(publishable, 0)
    dependents: dict[str, set[str]] = {name: set() for name in publishable}

    for name, pkg in publishable.items():
        deps = {
            str(dep["name"])
            for dep in pkg.get("dependencies", [])
            if dep.get("path")
            and dep.get("kind") in (None, "build")
            and str(dep["name"]) in publishable
        }
        in_degree[name] = len(deps)
        for dep_name in deps:
            dependents[dep_name].add(name)

    ready: list[tuple[int, str]] = [
        _canonical_rank(name) for name, degree in in_degree.items() if degree == 0
    ]
    heapq.heapify(ready)

    ordered: list[Mapping[str, Any]] = []
    while ready:
        _, name = heapq.heappop(ready)
        ordered.append(publishable[name])
        for dependent in dependents[name]:
            in_degree[dependent] -= 1
            if in_degree[dependent] == 0:
                heapq.heappush(ready, _canonical_rank(dependent))

    if len(ordered) != len(publishable):
        raise ReleaseError("workspace dependency cycle prevents release ordering")
    return ordered


def resolve_plan(tag: str, run: Run) -> tuple[list[Target], dict[str, Any]]:
    """Resolve `TAG` to an ordered list of crates and loaded workspace metadata."""
    target = parse_tag(tag)
    metadata = workspace_metadata(run)
    packages = metadata["packages"]
    by_name = {str(pkg["name"]): pkg for pkg in packages}

    if target.package == "workspace":
        ordered = topological_order(packages)
        facade = by_name.get("libtmux")
        if facade is None or not is_publishable(facade):
            raise ReleaseError("no publishable workspace member is called libtmux")
        if facade["version"] != target.version:
            raise ReleaseError(
                f"libtmux is {facade['version']} in the manifest, but the tag says {target.version}"
            )
        for pkg in ordered:
            name = str(pkg["name"])
            version = str(pkg["version"])
            if name != "tmux-mcp" and version != target.version:
                raise ReleaseError(
                    f"{name} is {version} in the manifest, expected {target.version} for {tag}"
                )
        return [Target(str(pkg["name"]), str(pkg["version"])) for pkg in ordered], metadata

    pkg = by_name.get(target.package)
    if pkg is None:
        raise ReleaseError(f"no workspace member is called {target.package}")
    if not is_publishable(pkg):
        raise ReleaseError(f"{target.package} is not publishable")
    if pkg["version"] != target.version:
        raise ReleaseError(
            f"{target.package} is {pkg['version']} in the manifest, but the tag says {target.version}"
        )
    return [target], metadata


def check_external_dependencies(
    planned: Sequence[Target],
    metadata: Mapping[str, Any],
    lookup: Callable[[Target], str | None] | None = None,
) -> None:
    """Check each workspace pin and look up dependencies outside this release."""
    check_registry = registry_checksum if lookup is None else lookup
    by_name = {str(pkg["name"]): pkg for pkg in metadata["packages"]}
    covered: set[str] = set()

    for target in planned:
        pkg = by_name[target.package]
        checked_deps: set[str] = set()
        for dep in pkg.get("dependencies", []):
            if not dep.get("path") or dep.get("kind") not in (None, "build"):
                continue
            dep_name = str(dep["name"])
            dep_pkg = by_name.get(dep_name)
            if dep_pkg is None or not is_publishable(dep_pkg):
                raise ReleaseError(
                    f"{target.package} {target.version} depends on unpublishable workspace member {dep_name}"
                )
            dep_version = str(dep_pkg["version"])
            req = str(dep.get("req", ""))
            if req.startswith("=") and req[1:] != dep_version:
                raise ReleaseError(
                    f"{target.package} {target.version} requires {dep_name} {req}, but manifest is {dep_version}"
                )
            if dep_name in covered or dep_name in checked_deps:
                continue
            checked_deps.add(dep_name)
            if check_registry(Target(dep_name, dep_version)) is None:
                raise ReleaseError(
                    f"{target.package} {target.version} requires workspace dependency "
                    f"{dep_name} {dep_version}, which is not on crates.io"
                )
        covered.add(target.package)


def release_notes(target: Target, repository: str, workspace_version: str | None) -> str:
    """Brief upgraders on the release and link to the changelog at the tag."""
    base = f"https://github.com/{repository}/blob/{quote(target.tag, safe='@')}"
    root = pathlib.Path("CHANGELOG.md")
    crate = pathlib.Path("crates") / target.package / root
    if crate.is_file():
        link = f"[{target.package} changelog]({base}/{crate.as_posix()})"
    elif root.is_file():
        link = f"[Workspace changelog]({base}/{root})"
    else:
        return f"`{target.package}` {target.version}."
    if not root.is_file():
        return link
    text = root.read_text(encoding="utf-8")
    if workspace_version is not None:
        summary = release_summary(text, workspace_version)
    else:
        summary = release_summary(text, f"{target.package} {target.version}", target.version)
    # GitHub resolves relative links from the release page, outside the tagged tree.
    summary = re.sub(
        r"(?m)(\]\(|^\[[^\]\n]+\]:[ \t]+)([^\s)]+)",
        lambda match: match[1] + urljoin(f"{base}/{root}", match[2]),
        summary,
    )
    return f"{summary}\n\n{link}" if summary else link


def release_commands(
    tag: str, target: Target, crate_file: str, repository: str, notes: str | None
) -> list[str]:
    """The `gh release` command that attaches the crate, as an argument list."""
    if notes is None:
        return ["gh", "release", "upload", tag, crate_file, "--repo", repository, "--clobber"]
    flags: list[str] = []
    if "-" in target.version:
        notes += " This is a prerelease."
        flags.append("--prerelease")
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


def resolve(tag: str, run: Run) -> Target:
    target = parse_tag(tag)
    metadata = workspace_metadata(run)
    check_manifest(target, json.dumps(metadata))
    return target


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


def sparse_index_path(package: str) -> str:
    """Return the Cargo sparse-index path (`https://index.crates.io/<path>`) for `package`."""
    lower = package.lower()
    if len(lower) == 1:
        return f"1/{lower}"
    if len(lower) == 2:
        return f"2/{lower}"
    if len(lower) == 3:
        return f"3/{lower[0]}/{lower}"
    return f"{lower[:2]}/{lower[2:4]}/{lower}"


def sparse_index_contains(target: Target, expected_checksum: str) -> bool:
    """Return True if index.crates.io lists `target` with `expected_checksum` and unyanked."""
    url = f"https://index.crates.io/{sparse_index_path(target.package)}"
    query = request.Request(
        url,
        headers={
            "User-Agent": "libtmux-rs release (https://github.com/libtmux/libtmux-rs)",
            "Cache-Control": "no-cache",
            "Accept": "text/plain",
        },
    )
    try:
        with request.urlopen(query, timeout=15) as response:
            if response.status != HTTPStatus.OK or response.url != url:
                return False
            body = response.read().decode("utf-8", errors="replace")
    except HTTPError as error:
        error.close()
        return False
    except (OSError, HTTPException):
        return False

    expected = expected_checksum.lower()
    for line in body.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            entry = json.loads(line)
        except ValueError:
            continue
        if not isinstance(entry, dict):
            continue
        if (
            entry.get("name") == target.package
            and entry.get("vers") == target.version
            and isinstance(entry.get("cksum"), str)
            and entry["cksum"].lower() == expected
            and entry.get("yanked") is False
        ):
            return True
    return False


def wait_for_registry(
    target: Target,
    expected_checksum: str,
    *,
    timeout_seconds: float = 120.0,
    sleep: Callable[[float], None] = time.sleep,
    monotonic: Callable[[], float] = time.monotonic,
    checksum_lookup: Callable[[Target], str | None] | None = None,
    index_lookup: Callable[[Target, str], bool] | None = None,
) -> None:
    """Wait until crates.io API and sparse index both serve the newly published crate."""
    get_checksum = registry_checksum if checksum_lookup is None else checksum_lookup
    has_index = sparse_index_contains if index_lookup is None else index_lookup
    expected = expected_checksum.lower()
    deadline = monotonic() + timeout_seconds
    attempt = 0

    while True:
        published: str | None = None
        try:
            published = get_checksum(target)
        except ReleaseError as error:
            # Fail immediately on permanent conflicts (yanked or invalid metadata), retry transient reads.
            if "is yanked" in str(error):
                raise
            published = None

        if published is not None:
            if published != expected:
                raise ReleaseError(
                    f"checksum differs for {target.package} {target.version} "
                    f"(crates.io {published}, staged {expected})"
                )
            if has_index(target, expected):
                return

        remaining = deadline - monotonic()
        if remaining <= 0:
            raise ReleaseError(
                f"timed out waiting for {target.package} {target.version} to appear in the crates.io index"
            )
        delay = RETRY_DELAYS_SECONDS[min(attempt, len(RETRY_DELAYS_SECONDS) - 1)]
        sleep(min(delay, remaining))
        attempt += 1


def file_sha256(path: pathlib.Path | str) -> str:
    """Return lowercase hex SHA-256 of `path`."""
    try:
        with open(path, "rb") as archive:
            return hashlib.file_digest(archive, "sha256").hexdigest()
    except OSError as error:
        raise ReleaseError(f"could not read staged crate {path} ({error})") from error


def registry_matches(target: Target, archive_path: pathlib.Path | str | None = None) -> bool:
    """Check the staged archive against the exact published version, if present."""
    staged_checksum = file_sha256(target.crate_file if archive_path is None else archive_path)
    published_checksum = registry_checksum(target)
    if published_checksum is None:
        return False
    if staged_checksum != published_checksum:
        raise ReleaseError(
            f"checksum differs for {target.package} {target.version} "
            f"(crates.io {published_checksum}, staged {staged_checksum})"
        )
    return True


def _write_outputs(environ: Mapping[str, str], fields: Mapping[str, str]) -> None:
    lines = "".join(f"{key}={value}\n" for key, value in fields.items())
    destination = environ.get("GITHUB_OUTPUT")
    if destination:
        with open(destination, "a", encoding="utf-8") as output:
            output.write(lines)
    sys.stdout.write(lines)


def _released_versions(planned: Sequence[Target]) -> dict[str, str]:
    """The planned versions later jobs act on, empty for a crate the plan leaves out.

    The CLI crates get prebuilt binaries, and `libtmux` gets its documentation.
    """
    versions = {target.package: target.version for target in planned}
    return {
        "tmux_workspace_version": versions.get("tmux-workspace", ""),
        "tmux_mcp_version": versions.get("tmux-mcp", ""),
        "libtmux_version": versions.get("libtmux", ""),
    }


def plan_command(tag: str, environ: Mapping[str, str], run: Run) -> int:
    planned, metadata = resolve_plan(tag, run)
    check_external_dependencies(planned, metadata)
    crates_json = json.dumps(
        [
            {
                "package": t.package,
                "version": t.version,
                "tag": t.tag,
                "crate_file": t.crate_file,
            }
            for t in planned
        ],
        separators=(",", ":"),
    )
    _write_outputs(
        environ,
        {
            "crates": crates_json,
            "count": str(len(planned)),
            **_released_versions(planned),
        },
    )
    return 0


def stage_command(
    tag: str,
    stage_dir_arg: str,
    environ: Mapping[str, str],
    run: Run,
) -> int:
    planned, metadata = resolve_plan(tag, run)
    check_external_dependencies(planned, metadata)

    stage_dir = pathlib.Path(stage_dir_arg)
    if stage_dir.exists():
        shutil.rmtree(stage_dir)
    stage_dir.mkdir(parents=True, exist_ok=True)

    if len(planned) > 1:
        package_cmd = ["cargo", "package", "--workspace", "--locked", "--no-verify"]
        for pkg in metadata["packages"]:
            if not is_publishable(pkg):
                package_cmd.extend(["--exclude", str(pkg["name"])])
    else:
        package_cmd = [
            "cargo",
            "package",
            "--package",
            planned[0].package,
            "--locked",
            "--no-verify",
        ]
    result = run(package_cmd, check=False)
    if result.returncode != 0:
        raise ReleaseError(f"cargo package failed for {tag}")

    entries: list[dict[str, Any]] = []
    for target in planned:
        source = pathlib.Path(target.crate_file)
        staged = stage_dir / f"{target.package}-{target.version}.crate"
        try:
            shutil.copy2(source, staged)
        except OSError as error:
            raise ReleaseError(f"could not stage {source} to {staged}: {error}") from error
        sha256 = file_sha256(staged)
        published = registry_matches(target, staged)
        entries.append(
            {
                "package": target.package,
                "version": target.version,
                "tag": target.tag,
                "crate_file": staged.as_posix(),
                "sha256": sha256,
                "published": published,
            }
        )

    plan_file = stage_dir / "plan.json"
    plan_file.write_text(
        json.dumps({"tag": tag, "crates": entries}, indent=2) + "\n", encoding="utf-8"
    )

    needs_publish = "true" if any(not entry["published"] for entry in entries) else "false"
    _write_outputs(
        environ,
        {
            "needs_publish": needs_publish,
            "stage_dir": stage_dir.as_posix(),
            **_released_versions(planned),
        },
    )
    return 0


def _load_stage_plan(stage_dir_arg: str) -> dict[str, Any]:
    plan_path = pathlib.Path(stage_dir_arg) / "plan.json"
    try:
        data = json.loads(plan_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise ReleaseError(f"could not read staged plan {plan_path}: {error}") from error
    if not isinstance(data, dict) or not isinstance(data.get("crates"), list):
        raise ReleaseError(f"invalid staged plan in {plan_path}")
    return data


def publish_command(stage_dir_arg: str, run: Run) -> int:
    data = _load_stage_plan(stage_dir_arg)
    for entry in data["crates"]:
        target = Target(str(entry["package"]), str(entry["version"]))
        staged = pathlib.Path(str(entry["crate_file"]))
        expected_sha = str(entry["sha256"])

        if entry.get("published") is True or registry_matches(target, staged):
            sys.stderr.write(f"Skipping {target.package} {target.version}: already on crates.io\n")
            continue

        result = run(
            ["cargo", "publish", "--package", target.package, "--locked", "--no-verify"],
            check=False,
        )
        if result.returncode != 0:
            raise ReleaseError(f"cargo publish failed for {target.package} {target.version}")
        wait_for_registry(target, expected_sha)
    return 0


def ensure_tag(tag: str, head_sha: str, run: Run) -> None:
    """Ensure `origin` has `tag` pointing at `head_sha`, creating and pushing it if absent."""
    ref = f"refs/tags/{tag}"
    peeled = f"{ref}^{{}}"
    lookup = run(
        ["git", "ls-remote", "--tags", "origin", ref, peeled],
        capture_output=True,
        text=True,
        check=False,
    )
    if lookup.returncode != 0:
        raise ReleaseError(f"git ls-remote failed for {tag}: {lookup.stderr.strip()}")

    refs: dict[str, str] = {}
    for line in lookup.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        sha, _, ref_name = line.partition("\t")
        if sha and ref_name:
            refs[ref_name] = sha

    remote_sha = refs.get(peeled) or refs.get(ref)
    if remote_sha is not None:
        if remote_sha != head_sha:
            raise ReleaseError(f"tag {tag} points to {remote_sha}, not {head_sha}")
        return

    tag_result = run(["git", "tag", "-f", tag, head_sha], check=False)
    if tag_result.returncode != 0:
        raise ReleaseError(f"git tag failed for {tag}")
    push_result = run(["git", "push", "origin", ref], check=False)
    if push_result.returncode != 0:
        raise ReleaseError(f"git push failed for {tag}")


def release_command(stage_dir_arg: str, environ: Mapping[str, str], run: Run) -> int:
    repository = environ.get("GITHUB_REPOSITORY", "")
    if not repository:
        raise ReleaseError("GITHUB_REPOSITORY is not set")
    data = _load_stage_plan(stage_dir_arg)
    head = run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, check=False)
    if head.returncode != 0 or not head.stdout.strip():
        raise ReleaseError(f"git rev-parse HEAD failed: {head.stderr.strip()}")
    head_sha = head.stdout.strip()
    plan = parse_tag(str(data.get("tag", "")))

    for entry in data["crates"]:
        tag = str(entry["tag"])
        ensure_tag(tag, head_sha, run)
        status = attach(
            [tag, str(entry["package"]), str(entry["version"]), str(entry["crate_file"])],
            environ,
            run,
            workspace_version=plan.version if plan.package == "workspace" else None,
        )
        if status != 0:
            return status
    return 0


def attach(
    args: Sequence[str],
    environ: Mapping[str, str],
    run: Run,
    *,
    workspace_version: str | None = None,
) -> int:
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
    target = Target(package, version)
    notes = None if exists else release_notes(target, repository, workspace_version)
    command = release_commands(tag, target, crate_file, repository, notes)
    return run(command, check=False).returncode


def main(argv: Sequence[str], environ: Mapping[str, str], run: Run = subprocess.run) -> int:
    try:
        if len(argv) == 2 and argv[0] in {"target", "registry"}:
            target = resolve(argv[1], run)
            if argv[0] == "target":
                fields = {
                    "package": target.package,
                    "version": target.version,
                    "crate_file": target.crate_file,
                }
            else:
                fields = {"published": "true" if registry_matches(target) else "false"}
            _write_outputs(environ, fields)
            return 0
        if len(argv) == 5 and argv[0] == "attach":
            return attach(argv[1:], environ, run)
        if len(argv) == 2 and argv[0] == "plan":
            return plan_command(argv[1], environ, run)
        if len(argv) in (2, 3) and argv[0] == "stage":
            stage_dir = argv[2] if len(argv) == 3 else DEFAULT_STAGE_DIR
            return stage_command(argv[1], stage_dir, environ, run)
        if len(argv) in (1, 2) and argv[0] == "publish":
            stage_dir = argv[1] if len(argv) == 2 else DEFAULT_STAGE_DIR
            return publish_command(stage_dir, run)
        if len(argv) in (1, 2) and argv[0] == "release":
            stage_dir = argv[1] if len(argv) == 2 else DEFAULT_STAGE_DIR
            return release_command(stage_dir, environ, run)
    except ReleaseError as error:
        sys.stderr.write(f"::error::release-crate: {error}\n")
        return 1
    sys.stderr.write(
        "usage: release_crate.py target TAG\n"
        "       release_crate.py registry TAG\n"
        "       release_crate.py attach TAG PACKAGE VERSION CRATE_FILE\n"
        "       release_crate.py plan TAG\n"
        "       release_crate.py stage TAG [STAGE_DIR]\n"
        "       release_crate.py publish [STAGE_DIR]\n"
        "       release_crate.py release [STAGE_DIR]\n"
    )
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], os.environ))
