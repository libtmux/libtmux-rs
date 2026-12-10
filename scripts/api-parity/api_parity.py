#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Record and check the declared native blocking/Tokio API parity inventory.

    api_parity.py --record
    api_parity.py --check-inventory
    api_parity.py --require-parity

Both native clients live in the `libtmux` package, under `libtmux::blocking`
and `libtmux::tokio`, so one inventory holds the two subtrees this compares.
The strict check fails on differences or missing feature-profile evidence.
Inventory freshness alone never reports complete runtime API parity.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import textwrap
import tomllib
from collections import Counter, defaultdict
from pathlib import Path
from typing import Any

import profiles as profile_evidence
from inventory import (
    CLIENTS,
    FACADE,
    client_of,
    declaration_kind,
    declaration_path,
    namespace,
    split,
)

CORE = "libtmux-core"
PACKAGES = (CORE, FACADE)
BLOCKING, TOKIO = CLIENTS
JSON_REPORT = Path("crates/libtmux/docs/api-parity.json")
MARKDOWN_REPORT = Path("crates/libtmux/docs/api-parity.md")
MAPPINGS = Path("scripts/api-parity/mappings.json")
OBJECTS = frozenset(("Session", "Window", "Pane", "Client", "WindowLink"))
CONFIG = frozenset(
    (
        "Server",
        "RequestOptions",
        "RequestTimeout",
        "CancellationToken",
        "DispatchLimits",
        "OutputLimits",
    )
)
BUILDERS = frozenset(
    ("NewSession", "NewWindowOptions", "SplitOptions", "JoinOptions", "CaptureOptions")
)
BLOCKING_IMPORTS = {
    "Command": "libtmux_core::command::Command",
    "CreatedSession": "libtmux_core::receipt::CreatedSession",
    "Effect": "libtmux_core::error::Effect",
    "Error": "libtmux_core::error::Error",
    "NewSession": "libtmux_core::new_session::NewSession",
    "PaneId": "libtmux_core::target::PaneId",
    "PaneKey": "libtmux_core::receipt::PaneKey",
    "SessionId": "libtmux_core::target::SessionId",
    "WindowLinkSnapshot": "libtmux_core::window_link::WindowLinkSnapshot",
    "CleanupErrors": "libtmux_core::supervision::CleanupErrors",
}


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def path_parts(line: str) -> list[str]:
    """A record's path below the crate, and below its client's module if it has one."""
    path = declaration_path(line)
    parts = path.split("::")[1:]
    client = client_of(line)
    return parts[1:] if client and path.startswith(f"{namespace(client)}::") else parts


def owner_and_name(line: str) -> tuple[str, str]:
    parts = path_parts(line)
    return (parts[-2], parts[-1]) if len(parts) > 1 else (parts[0], parts[0])


def group_for(line: str) -> str:
    parts = path_parts(line)
    owner, name = owner_and_name(line)
    if "plan" in parts or name == "run_plan":
        return "plans"
    if (
        "control" in parts
        or any(part.startswith("Control") for part in parts)
        or name.startswith("stream_output")
    ):
        return "control-and-streams"
    if "query" in parts or any(part.endswith("Fields") for part in parts):
        return "query-and-schema"
    if "test" in parts:
        return "test-support"
    if owner in OBJECTS or parts[0] in OBJECTS:
        return "objects-and-accessors"
    if owner in BUILDERS or parts[0] in BUILDERS or any(part.endswith("Builder") for part in parts):
        return "builders"
    if any(
        "Error" in part or part in ("CommandResult", "CreatedSession", "Effect", "PaneWait")
        for part in parts
    ):
        return "output-and-errors"
    if any(part.endswith(("Snapshot", "Key")) for part in parts):
        return "snapshots-and-identities"
    if parts[0] == "Server":
        if name in ("at", "new", "builder", "with_executable", "shutdown", "close_ordinary"):
            return "configuration-and-lifecycle"
        return "server-operations"
    if parts[0] in CONFIG or parts[0].endswith("Limits"):
        return "configuration-and-lifecycle"
    return "shared-and-other-types"


def read_inventory(root: Path, package: str) -> tuple[list[str], dict[str, str | int]]:
    relative = f"crates/{package}/docs/public-api.txt"
    data = (root / relative).read_bytes()
    if not data.endswith(b"\n") or b"\r" in data:
        raise ValueError(f"inventory must use complete LF lines: {relative}")
    lines = data.decode().splitlines()
    if not lines or len(lines) != len(set(lines)) or lines != sorted(lines):
        raise ValueError(f"inventory must be nonempty, sorted and unique: {relative}")
    for line in lines:
        declaration_path(line)
    return lines, {"path": relative, "sha256": digest(data), "records": len(lines)}


class Names:
    """What a public path stands for, so one type reads the same on both clients.

    Both clients re-export core types, and a signature prints whichever public
    path rustdoc reaches first: `libtmux::Error`, `libtmux::blocking::Error` or
    `libtmux::tokio::Error`. Every alias of a core path resolves to that core
    path on both sides; only a client's own namespace is then renamed.
    """

    def __init__(self, lines: list[str]) -> None:
        self.exact: dict[str, str] = {}
        self.globs: dict[str, str] = {}
        for line in lines:
            if " = " not in line or declaration_kind(line) == "impl":
                continue
            public, target = line.split(" = ", 1)
            if not target.startswith("libtmux_core::"):
                continue
            if (
                declaration_kind(line) == "use"
                and public.endswith("::*")
                and target.endswith("::*")
            ):
                self.globs[declaration_path(public).removesuffix("::*")] = target.removesuffix(
                    "::*"
                )
            else:
                self.exact[declaration_path(public)] = target
        # One pass each, longest path first so a nested alias beats its parent.
        self._exact = self._pattern(self.exact, r"(?!\w)")
        self._globs = self._pattern(self.globs, r"::(?=\w)")

    @staticmethod
    def _pattern(paths: dict[str, str], tail: str) -> re.Pattern[str] | None:
        if not paths:
            return None
        alternatives = "|".join(re.escape(path) for path in sorted(paths, key=lambda p: -len(p)))
        return re.compile(rf"(?<![\w:])({alternatives}){tail}")

    def resolve(self, line: str) -> str:
        if self._exact is not None:
            line = self._exact.sub(lambda match: self.exact[match[1]], line)
        if self._globs is not None:
            line = self._globs.sub(lambda match: self.globs[match[1]] + "::", line)
        return line

    def client(self, client: str) -> dict[str, str]:
        """The aliases a client's own module declares."""
        return {
            public: target
            for public, target in sorted(self.exact.items())
            if public.startswith(namespace(client) + "::")
        }


def own_namespace(line: str, client: str) -> str:
    """Rename the client's own module path, and the `crate::` spelling of it, to `driver::`.

    A bound that rustdoc cannot reach by a public path prints as the source
    writes it, `crate::blocking::query::Matcher`; the other client writes
    `crate::tokio::query::Matcher` for the same thing.
    """
    return line.replace(f"{namespace(client)}::", "driver::").replace(
        f"crate::{client}::", "driver::"
    )


def normalise(line: str, client: str, names: Names) -> str:
    # Resolve shared aliases before replacing only the client namespace.
    line = own_namespace(names.resolve(line), client)
    if client == BLOCKING and not line.startswith(("impl ", "impl<")):
        for name, target in BLOCKING_IMPORTS.items():
            line = re.sub(rf"(?<![\w:]){name}(?![\w:])", lambda _, value=target: value, line)
    return parameter_names(line)


def function_input_range(line: str) -> tuple[int, int] | None:
    found = re.search(r"\bfn\b", line)
    if not found:
        return None
    stack = []
    start = None
    opening = {"<": ">", "(": ")", "[": "]", "{": "}"}
    for index in range(found.end(), len(line)):
        char = line[index]
        if char == "(" and not stack:
            start = index
            break
        if char in opening:
            stack.append(opening[char])
        elif stack and char == stack[-1] and line[index - 1] != "-":
            stack.pop()
    if start is None:
        return None
    for index in range(start + 1, len(line)):
        char = line[index]
        if char in opening:
            stack.append(opening[char])
        elif stack and char == stack[-1] and line[index - 1] != "-":
            stack.pop()
        elif not stack and char == ")":
            return start, index
    raise ValueError("incomplete public function input list")


def parameter_names(line: str) -> str:
    """Argument labels do not participate in a Rust function's call contract."""
    bounds = function_input_range(line)
    if bounds is None:
        return line
    start, end = bounds
    opening = {"<": ">", "(": ")", "[": "]", "{": "}"}
    stack = []
    arguments = []
    at = start + 1
    for index in range(at, end + 1):
        char = line[index]
        if char in opening:
            stack.append(opening[char])
        elif stack and char == stack[-1] and line[index - 1] != "-":
            stack.pop()
        elif not stack and char in (",", ")"):
            argument = line[at:index].strip()
            arguments.append(re.sub(r"^(?:mut )?(?!self\b)\w+: (?!:)", "", argument))
            at = index + 1
            if char == ")":
                return line[: start + 1] + ", ".join(arguments) + line[index:]
    raise ValueError("incomplete public function input list")


def record_key(line: str, client: str, names: Names) -> str:
    """What pairs a record with its counterpart in the other client."""
    if declaration_kind(line) == "impl":
        return own_namespace(names.resolve(line), client)
    return (
        f"{declaration_kind(line)} {declaration_path(line).removeprefix(namespace(client) + '::')}"
    )


def output_type(line: str | None) -> str | None:
    if line is None or declaration_kind(line) != "function" or ": " not in line:
        return None
    bounds = function_input_range(line)
    if bounds is None:
        raise ValueError("public function has no input list")
    suffix = line[bounds[1] + 1 :].strip()
    return suffix.removeprefix("-> ").split(" where ", 1)[0] if suffix.startswith("-> ") else "()"


def compare_record(blocking: str | None, tokio: str | None, names: Names) -> str:
    if blocking is None:
        return "missing-blocking"
    if tokio is None:
        return "missing-tokio"
    left = normalise(blocking, BLOCKING, names)
    right = normalise(tokio, TOKIO, names)
    if left == right:
        return "matching"
    if re.sub(r"\basync\s+fn\b", "fn", left) == re.sub(r"\basync\s+fn\b", "fn", right):
        return "runtime-async-only"
    return "declaration-difference"


def feature_evidence(root: Path, package: str) -> dict[str, Any]:
    path = root / "crates" / package
    manifest_data = (path / "Cargo.toml").read_bytes()
    manifest = tomllib.loads(manifest_data.decode())
    guards = []
    for source in sorted((path / "src").rglob("*.rs")):
        text = source.read_text()
        for match in re.finditer(r"(?m)^\s*#\[\s*cfg(?:_attr)?\s*\(", text):
            start = text.index("#[", match.start())
            end = start + 2
            depth = 1
            quoted = escaped = False
            while end < len(text) and depth:
                char = text[end]
                if quoted:
                    if escaped:
                        escaped = False
                    elif char == "\\":
                        escaped = True
                    elif char == '"':
                        quoted = False
                elif char == '"':
                    quoted = True
                elif char == "[":
                    depth += 1
                elif char == "]":
                    depth -= 1
                end += 1
            if depth:
                raise ValueError(f"incomplete cfg attribute in {source.relative_to(root)}")
            attribute = " ".join(text[start:end].split())
            if "feature" not in attribute:
                continue
            following = next(
                (
                    line.strip()
                    for line in text[end:].splitlines()
                    if line.strip() and not line.lstrip().startswith("//")
                ),
                "",
            )
            guards.append(
                {
                    "source": str(source.relative_to(root)),
                    "attribute": attribute,
                    "following": following,
                }
            )
    return {
        "manifest": str((path / "Cargo.toml").relative_to(root)),
        "manifest_sha256": digest(manifest_data),
        "definitions": manifest.get("features", {}),
        "source_feature_directives": guards,
        "per_item_minimal_profiles": "not encoded by the checked-in all-features inventory",
    }


def stale_hint(declaration: str, lines: list[str]) -> str:
    """What the inventory holds where a mapped declaration used to be, so a review can compare."""
    kind = declaration_kind(declaration)
    path = declaration_path(declaration)
    header = declaration.split(" for ", 1)[0] if kind == "impl" else ""
    for line in lines:
        if (
            declaration_kind(line) == kind
            and declaration_path(line) == path
            and (kind != "impl" or line.split(" for ", 1)[0] == header)
        ):
            return f"; the inventory now has: {line}"
    return "; the inventory no longer has that path"


def same_workspace_core(root: Path) -> bool:
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    origin = manifest.get("workspace", {}).get("dependencies", {}).get("libtmux-core", {})
    return origin.get("path") == "crates/libtmux-core" and (
        tomllib.loads((root / "crates" / FACADE / "Cargo.toml").read_text())
        .get("dependencies", {})
        .get("libtmux-core", {})
        .get("workspace")
        is True
    )


def checked_mappings(
    root: Path,
    inventories: dict[str, list[str]],
    names: Names,
    compiled_profiles: dict[str, Any] | None = None,
) -> tuple[dict[str, dict[str, Any]], str]:
    """Validate individual mappings; no prefix or missing-counterpart waiver exists."""
    path = root / MAPPINGS
    data = path.read_bytes()
    policy = json.loads(data)
    if set(policy) != {"schema_version", "mappings"} or policy["schema_version"] != 1:
        raise ValueError("unsupported parity mapping schema")
    same_core = same_workspace_core(root)
    clients = split(inventories[FACADE])
    mapped = {}
    identifiers = set()
    for entry in policy["mappings"]:
        required = {"id", "kind", "reason", "blocking", "tokio", "evidence"}
        if not required <= entry.keys() or not entry["reason"].strip() or not entry["id"]:
            raise ValueError("parity mapping needs an ID, reason and exact declarations")
        if entry["id"] in identifiers:
            raise ValueError(f"duplicate parity mapping ID: {entry['id']}")
        identifiers.add(entry["id"])
        present = []
        for side in CLIENTS:
            for declaration in entry[side]:
                if declaration not in clients[side]:
                    raise ValueError(
                        f"stale or missing {side} declaration in mapping {entry['id']}"
                        + stale_hint(declaration, clients[side])
                    )
                if declaration in mapped:
                    raise ValueError(f"declaration mapped twice: {declaration}")
                present.append((side, declaration))
        if not present:
            raise ValueError("empty parity mapping")
        for proof in entry["evidence"]:
            source = Path(proof["source"])
            if (
                source.is_absolute()
                or ".." in source.parts
                or not (root / source).resolve().is_relative_to(root.resolve())
                or not proof["contains"]
                or proof["contains"] not in (root / source).read_text()
            ):
                raise ValueError(f"mapping evidence changed: {entry['id']}")
        kind = entry["kind"]
        if kind == "shared-core-export":
            facade = entry["facade"]
            origin = entry["cargo_origin"]
            if not same_core or facade not in inventories[FACADE] or " = " not in facade:
                raise ValueError(
                    "shared mapping needs the same workspace Cargo core and a real facade export"
                )
            route = facade.split(" = ", 1)[1]
            if not origin.startswith("libtmux_core::") or not (
                origin == route or origin.startswith(route + "::")
            ):
                raise ValueError("shared mapping changes Cargo type identity")
            if origin != route:
                public_origin = origin.removesuffix("::*")
                if not any(declaration_path(line) == public_origin for line in inventories[CORE]):
                    raise ValueError("shared module route does not prove a public core path")
            for _, declaration in present:
                if " = " not in declaration or declaration.split(" = ", 1)[1] != origin:
                    raise ValueError("shared mapping is not the same Cargo-origin alias")
            status = "verified-shared-core"
        elif kind == "iteration-adapter":
            if len(entry["blocking"]) != 1 or len(entry["tokio"]) != 1:
                raise ValueError("iteration adapter needs one concrete receiver in each driver")
            left, right = entry["blocking"][0], entry["tokio"][0]
            if not left.startswith("impl Iterator for ") or not right.startswith(
                "impl Stream for "
            ):
                raise ValueError(
                    "iteration adapter needs standard Iterator and Stream implementations"
                )
            if normalise(left, BLOCKING, names) != normalise(right, TOKIO, names).replace(
                "impl Stream ", "impl Iterator ", 1
            ):
                raise ValueError("iteration adapter changes its concrete receiver")
            if compiled_profiles is None:
                raise ValueError("iteration adapter requires compiled associated Item evidence")
            values = []
            for client, implementation in zip(CLIENTS, (left, right), strict=True):
                prefix = implementation + " ::type Item = "
                definitions = [
                    line.removeprefix(prefix)
                    for line in compiled_profiles["baselines"][client]["associated_types"]
                    if line.startswith(prefix)
                ]
                if len(definitions) != 1:
                    raise ValueError("iteration adapter has no unambiguous compiled Item type")
                values.append(normalise(definitions[0], client, names))
            if values[0] != values[1]:
                raise ValueError(
                    "iteration adapter changes the compiled Item payload or error type"
                )
            status = "verified-adapter"
        elif kind == "closure-adapter":
            if len(entry["blocking"]) != 1 or len(entry["tokio"]) != 1:
                raise ValueError("closure adapter needs one actual callable on each side")
            signatures = []
            for client, declaration in present:
                if not declaration.startswith("function ") or ": " not in declaration:
                    raise ValueError("closure adapter is not a callable")
                signature = normalise(declaration.split(": ", 1)[1], client, names)
                signature = re.sub(r"\basync\s+fn\b", "fn", signature)
                signatures.append(re.sub(r"\bAsyncFn(Once|Mut)?\b", r"Fn\1", signature))
            if len(set(signatures)) != 1:
                raise ValueError("closure adapter changes input, output or error types")
            status = "verified-adapter"
        else:
            raise ValueError(f"unknown mapping kind: {kind}")
        for _, declaration in present:
            mapped[declaration] = {
                "id": entry["id"],
                "kind": kind,
                "reason": entry["reason"],
                "status": status,
                "_blocking": entry["blocking"],
            }
    return mapped, digest(data)


def profile_gaps(
    captured: dict[str, Any], clients: dict[str, list[str]], mappings: dict[str, dict[str, Any]]
) -> list[dict[str, Any]]:
    result = []
    accepted = {"matching", "runtime-async-only"}
    for profile in profile_evidence.expanded(captured, clients):
        declarations = {client: profile["clients"][client]["declarations"] for client in CLIENTS}
        # What this build re-exports from core, read from what it recorded.
        names = Names([*declarations[BLOCKING], *declarations[TOKIO]])
        native = {record_key(line, BLOCKING, names): line for line in declarations[BLOCKING]}
        gaps = []
        for line in declarations[TOKIO]:
            counterpart = native.get(record_key(line, TOKIO, names))
            status = compare_record(counterpart, line, names)
            mapping = mappings.get(line)
            if status not in accepted and not (
                mapping
                and set(mapping["_blocking"]) <= set(declarations[BLOCKING])
                and (counterpart is None or mapping["kind"] == "closure-adapter")
            ):
                gaps.append({"tokio": line, "blocking": counterpart, "status": status})
        native_types = {}
        for line in profile["clients"][BLOCKING]["associated_types"]:
            header, _, definition = line.partition(" ::type ")
            name, _, suffix = definition.partition(" = ")
            native_types[normalise(header, BLOCKING, names), name] = normalise(
                suffix, BLOCKING, names
            )
        type_gaps = []
        for line in profile["clients"][TOKIO]["associated_types"]:
            header, _, definition = line.partition(" ::type ")
            name, _, suffix = definition.partition(" = ")
            key = normalise(header, TOKIO, names)
            if key.startswith("impl Stream "):
                key = key.replace("impl Stream ", "impl Iterator ", 1)
            expected = normalise(suffix, TOKIO, names)
            actual = native_types.get((key, name))
            if actual != expected:
                type_gaps.append({"tokio": line, "blocking_definition": actual})
        result.append(
            {
                "profile": profile["name"],
                "platform": profile["target"],
                "tokio_records": len(declarations[TOKIO]),
                "blocking_records": len(declarations[BLOCKING]),
                "uncovered": gaps,
                "associated_type_differences": type_gaps,
            }
        )
    return result


def build_report(root: Path) -> dict[str, Any]:
    inventories = {}
    inputs = {}
    for package in PACKAGES:
        inventories[package], inputs[package] = read_inventory(root, package)
    clients = split(inventories[FACADE])
    facade = [line for line in inventories[FACADE] if client_of(line) is None]
    names = Names(inventories[FACADE])
    compiled_profiles, profile_issues = profile_evidence.load(root, clients)
    if (names.exact or names.globs) and not same_workspace_core(root):
        raise ValueError("shared aliases require the same workspace Cargo core identity")
    mappings, mapping_digest = checked_mappings(root, inventories, names, compiled_profiles)
    profile_checks = (
        [] if compiled_profiles is None else profile_gaps(compiled_profiles, clients, mappings)
    )
    sides = {
        client: {record_key(line, client, names): line for line in clients[client]}
        for client in CLIENTS
    }
    for client in CLIENTS:
        if len(sides[client]) != len(clients[client]):
            raise ValueError(f"colliding public record keys in {client}")
    groups: dict[str, dict[str, Any]] = defaultdict(
        lambda: {"shared_core": [], "facade": [], "drivers": []}
    )
    for line in inventories[CORE]:
        groups[group_for(line)]["shared_core"].append(line)
    for line in facade:
        groups[group_for(line)]["facade"].append(line)
    statuses: Counter[str] = Counter()
    raw_statuses: Counter[str] = Counter()
    capability_counts: Counter[str] = Counter()
    for key in sorted(sides[BLOCKING].keys() | sides[TOKIO].keys()):
        left = sides[BLOCKING].get(key)
        right = sides[TOKIO].get(key)
        raw_status = compare_record(left, right, names)
        raw_statuses[raw_status] += 1
        verified = [mappings[line] for line in (left, right) if line in mappings]
        status = verified[0]["status"] if verified else raw_status
        if right is None:
            status = "native-addition"
        if verified and len({item["status"] for item in verified}) != 1:
            raise ValueError(f"incompatible mappings for {key}")
        if raw_status == "declaration-difference" and not (
            len(verified) == 2
            and len({item["id"] for item in verified}) == 1
            and verified[0]["kind"] == "closure-adapter"
        ):
            status = raw_status
        statuses[status] += 1
        row: dict[str, Any] = {
            "key": key,
            "status": status,
            "raw_surface_status": raw_status,
            "blocking": left,
            "tokio": right,
        }
        if verified:
            row["verified_mappings"] = [
                {name: value for name, value in item.items() if not name.startswith("_")}
                for item in verified
            ]
        kind = declaration_kind(left or right or "")
        if kind == "function" and ": " in (left or right or ""):
            capability_counts[status] += 1
        if output_type(left) is not None or output_type(right) is not None:
            row["blocking_output"] = output_type(left)
            row["tokio_output"] = output_type(right)
        groups[group_for(left or right or "")]["drivers"].append(row)
    features = {package: feature_evidence(root, package) for package in PACKAGES}
    unresolved = profile_issues.copy()
    if any(
        profile["uncovered"] or profile["associated_type_differences"] for profile in profile_checks
    ):
        unresolved.append(
            "One or more compiled profiles have uncovered declarations or different associated types."
        )
    if compiled_profiles is None and any(
        line.startswith(("impl Iterator ", "impl Stream "))
        for client in CLIENTS
        for line in clients[client]
    ):
        unresolved.append(
            "Trait implementation associated Item types are omitted by the public ledger; stream/iterator item equivalence is not proved."
        )
    compatible = (
        "matching",
        "runtime-async-only",
        "verified-shared-core",
        "verified-adapter",
        "runtime-specific",
        "native-addition",
    )
    gaps = sum(count for status, count in statuses.items() if status not in compatible)
    coverage = {CORE: len(inventories[CORE]), FACADE: len(facade)}
    for client in CLIENTS:
        recorded = [
            row[client]
            for group in groups.values()
            for row in group["drivers"]
            if row[client] is not None
        ]
        if Counter(recorded) != Counter(clients[client]):
            raise ValueError(f"grouped coverage is not exact for {namespace(client)}")
        coverage[namespace(client)] = len(recorded)
    if Counter(line for group in groups.values() for line in group["facade"]) != Counter(facade):
        raise ValueError(f"grouped coverage is not exact for {FACADE}")
    if Counter(line for group in groups.values() for line in group["shared_core"]) != Counter(
        inventories[CORE]
    ):
        raise ValueError(f"grouped coverage is not exact for {CORE}")
    callable_owners = {}
    for client in CLIENTS:
        owners: dict[str, list[str]] = defaultdict(list)
        for line in clients[client]:
            if declaration_kind(line) == "function" and ": " in line:
                relative = declaration_path(line).removeprefix(namespace(client) + "::")
                owner, _, name = relative.rpartition("::")
                owners[owner].append(name)
        callable_owners[client] = dict(sorted(owners.items()))
    shared_owners: Counter[str] = Counter()
    for line in inventories[CORE]:
        if declaration_kind(line) == "function" and ": " in line:
            owner, _, _ = declaration_path(line).removeprefix("libtmux_core::").rpartition("::")
            shared_owners[owner] += 1
    source_rows = [
        row for group in groups.values() for row in group["drivers"] if row["tokio"] is not None
    ]
    covered = sum(row["status"] in compatible for row in source_rows)
    return {
        "schema_version": 3,
        "scope": "Tokio-to-native declared coverage in recorded feature profiles; behavior equivalence is not inferred",
        "parity_status": "incomplete" if gaps or unresolved else "declared-complete",
        "inputs": inputs,
        "mapping_policy": {"path": str(MAPPINGS), "sha256": mapping_digest},
        "coverage": coverage,
        "tokio_to_native": {
            "source_records": len(source_rows),
            "covered_records": covered,
            "uncovered_records": len(source_rows) - covered,
            "all_features_percent": (covered * 10000 // len(source_rows)) / 100,
            "native_additions": statuses["native-addition"],
        },
        "driver_status_counts": dict(sorted(statuses.items())),
        "raw_driver_record_counts": dict(sorted(raw_statuses.items())),
        "declared_function_counts": dict(sorted(capability_counts.items())),
        "callable_owners": callable_owners,
        "shared_callable_owners": dict(sorted(shared_owners.items())),
        "driver_aliases": {client: names.client(client) for client in CLIENTS},
        "count_definitions": {
            "raw_driver_record_counts": "Every driver path/declaration record, including aliases, fields, traits and variants; not a count of operations.",
            "driver_status_counts": "Tokio-to-native rows after individual mappings; native-only declarations are additions, not obligations. Original declarations/status remain visible.",
            "declared_function_counts": "Only callable function records, excluding re-export-only function records; getters/builders are still distinct calls, not distinct tmux commands.",
            "shared_core": "Pure shared definitions counted once in their defining crate, not alleged to be missing from either backend.",
        },
        "unresolved_proofs": unresolved,
        "runtime_allowance": "Only async fn versus fn with otherwise equal normalised declarations is automatic; no missing domain API is waived.",
        "features": features,
        "compiled_profiles": None
        if compiled_profiles is None
        else {
            "path": str(profile_evidence.EVIDENCE),
            "sha256": digest((root / profile_evidence.EVIDENCE).read_bytes()),
            "profiles": [entry["name"] for entry in compiled_profiles["profiles"]],
        },
        "profile_comparison": profile_checks,
        "groups": dict(sorted(groups.items())),
    }


def markdown(report: dict[str, Any]) -> str:
    def wrap(value: str) -> list[str]:
        return textwrap.wrap(value, width=80, break_long_words=False, break_on_hyphens=False)

    coverage = report["tokio_to_native"]
    lines = [
        "# Tokio to native public API coverage",
        "",
        f"Declared coverage status: **{report['parity_status'].upper()}**.",
        "",
        *wrap(
            f"All-feature Tokio declarations covered: {coverage['covered_records']}/{coverage['source_records']} ({coverage['all_features_percent']:g}%). Full declared coverage also requires every recorded feature profile and associated type to pass. Runtime behaviour equivalence is separate."
        ),
        "",
        "## Scope and counts",
        "",
        *wrap(
            "A record is an exported path, declaration, field, variant or trait implementation. It is not a distinct operation. Shared Cargo types are defined once in core; getters and builder setters are distinct calls, but do not each represent a tmux command."
        ),
        "",
        *wrap(
            "Coverage runs from Tokio to the native blocking driver. Native additions remain visible and do not waive a Tokio obligation. The comparison ignores argument labels and the runtime namespace, resolves shared Cargo aliases, and automatically permits only async fn versus fn. Closure and iteration differences need individual positive mappings."
        ),
        "",
        "| Inventory scope | Public records |",
        "| --- | ---: |",
        *(f"| `{scope}` | {count} |" for scope, count in report["coverage"].items()),
        "",
        "| Raw driver comparison | Records |",
        "| --- | ---: |",
        *(
            f"| {status} | {count} |"
            for status, count in report["raw_driver_record_counts"].items()
        ),
        "",
        *wrap(
            "Raw missing paths can represent different runtime interfaces or additional native entry points. The reviewed comparison below retains every raw declaration and status in the JSON; no namespace is exempted."
        ),
        "",
        "| Reviewed comparison | Records | Declared callable records |",
        "| --- | ---: | ---: |",
        *(
            f"| {status} | {count} | {report['declared_function_counts'].get(status, 0)} |"
            for status, count in report["driver_status_counts"].items()
        ),
        "",
        "## Object and workflow methods",
        "",
        *wrap(
            "Callable records exclude re-export-only function paths. Same-name calls can still have different inputs, outputs or errors; those types are compared separately. Shared Plan data and plan execution, snapshot data and object accessors, and control notices and subscriptions each retain their own obligations."
        ),
        "",
        "| Owner | Blocking calls | Tokio calls | Same names | Shared core calls |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    owners = report["callable_owners"]
    for owner in (
        "Server",
        "Session",
        "Window",
        "Pane",
        "Client",
        "WindowLink",
        "ServerBuilder",
        "CaptureOptions",
        "NewWindowOptions",
        "SplitOptions",
        "JoinOptions",
        "control::ControlSender",
        "control::ControlEvents",
        "control::PaneOutput",
    ):
        left = set(owners[BLOCKING].get(owner, []))
        right = set(owners[TOKIO].get(owner, []))
        origin = report["driver_aliases"][TOKIO].get(f"{namespace(TOKIO)}::{owner}", "")
        shared = (
            report["shared_callable_owners"].get(origin.rsplit("::", 1)[-1], 0) if origin else 0
        )
        lines.append(f"| `{owner}` | {len(left)} | {len(right)} | {len(left & right)} | {shared} |")
    lines += [
        "",
        *wrap(
            "Re-exported builders expose their defining core methods directly. Their zero driver-local counts do not mean those methods are absent; the shared core column counts that surface once."
        ),
        "",
        "## Grouped surface",
        "",
        "| Group | Shared core | Facade | Uncovered Tokio | Native additions | Different declarations |",
        "| --- | ---: | ---: | ---: | ---: | ---: |",
    ]
    adapters = {}
    missing: dict[str, list[str]] = defaultdict(list)
    for name, group in report["groups"].items():
        counts = Counter(row["status"] for row in group["drivers"])
        lines.append(
            f"| {name} | {len(group['shared_core'])} | {len(group['facade'])} | {counts['missing-blocking']} | {counts['native-addition']} | {counts['declaration-difference']} |"
        )
        for row in group["drivers"]:
            for mapping in row.get("verified_mappings", []):
                adapters[mapping["id"]] = mapping
            if (
                row["status"] == "missing-blocking"
                and row["tokio"].startswith("function ")
                and ": " in row["tokio"]
            ):
                path = declaration_path(row["tokio"]).removeprefix(namespace(TOKIO) + "::")
                owner, _, method = path.rpartition("::")
                missing[owner].append(method)
    lines += ["", "## Verified runtime adapters", ""]
    for identifier, mapping in sorted(adapters.items()):
        lines += [f"### `{identifier}`", "", *wrap(mapping["reason"]), ""]
    lines += [
        "## Compiled feature profiles",
        "",
        *wrap(
            "[Compact profile evidence](api-profiles.json) reconstructs each physical ledger byte for byte and checks associated Item/Fields types extracted from rustdoc. The checked scope is the recorded Linux named profiles below, including isolated features and control with plan. It does not assert every unrecorded feature combination or runtime behaviour."
        ),
        "",
        "| Profile | Tokio records | Blocking records | Uncovered | Associated type differences |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for row in report["profile_comparison"]:
        lines.append(
            f"| `{row['profile']}` | {row['tokio_records']} | {row['blocking_records']} | {len(row['uncovered'])} | {len(row['associated_type_differences'])} |"
        )
    lines += [
        "",
        "## Feature routing and proof limits",
        "",
        *wrap(
            "Both clients are modules of one package, so one manifest entry routes each feature to both. The compiled profiles above, not a comparison of two manifests, show whether a feature gates the same declarations in each client."
        ),
        "",
        "| Feature | Enables |",
        "| --- | --- |",
        *(
            f"| `{name}` | {', '.join(f'`{item}`' for item in enabled) or 'nothing'} |"
            for name, enabled in report["features"][FACADE]["definitions"].items()
        ),
        "",
    ]
    for proof in report["unresolved_proofs"]:
        lines += [*wrap(proof), ""]
    if not report["unresolved_proofs"]:
        lines += [
            *wrap(
                "No declaration, feature-profile or associated-type proof gap remains in this captured scope. This is not a runtime behaviour verdict; lifecycle, byte, receipt and cancellation contracts require their native tests."
            ),
            "",
        ]
    if missing:
        lines += ["## Uncovered native callable paths", ""]
        for owner, methods in sorted(missing.items()):
            lines += [
                f"### `{owner}` ({len(methods)})",
                "",
                *wrap(", ".join(f"`{method}`" for method in sorted(methods)) + "."),
                "",
            ]
    lines += [
        "## Verification",
        "",
        *wrap(
            "`just api-parity-inventory-check` verifies report freshness. It does not require coverage. `just api-parity-check` requires complete Tokio-to-native declarations and captured profile/type proof. CI rebuilds the public baselines and physical profiles before checking the compact evidence and strict comparison."
        ),
        "",
    ]
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--record", action="store_true")
    mode.add_argument("--check-inventory", action="store_true")
    mode.add_argument("--require-parity", action="store_true")
    mode.add_argument("--record-profiles", type=Path, metavar="CAPTURES")
    mode.add_argument("--check-profiles", type=Path, metavar="CAPTURES")
    args = parser.parse_args(argv)
    try:
        if args.record_profiles or args.check_profiles:
            baseline = read_inventory(args.root, FACADE)[0]
            captured = profile_evidence.record(
                args.root, args.record_profiles or args.check_profiles, baseline
            )
            expected = json.dumps(captured, indent=2, sort_keys=True) + "\n"
            path = args.root / profile_evidence.EVIDENCE
            if args.record_profiles:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(expected)
            elif not path.is_file() or path.read_text() != expected:
                raise ValueError(
                    "compiled profile evidence changed; review captures and run --record-profiles"
                )
            print(
                f"Compiled profiles {'recorded' if args.record_profiles else 'current'}: {len(captured['profiles'])}; API coverage is checked separately."
            )
            return 0
        report = build_report(args.root)
        expected = {
            JSON_REPORT: json.dumps(report, indent=2, sort_keys=True) + "\n",
            MARKDOWN_REPORT: markdown(report),
        }
        if args.record:
            for path, content in expected.items():
                (args.root / path).parent.mkdir(parents=True, exist_ok=True)
                (args.root / path).write_text(content)
        else:
            for path, content in expected.items():
                if not (args.root / path).is_file() or (args.root / path).read_text() != content:
                    raise ValueError(
                        f"parity inventory drift: {path}; review the changes and run --record"
                    )
        counts = report["driver_status_counts"]
        coverage = report["tokio_to_native"]
        print(
            f"Tokio-to-native declared coverage {report['parity_status'].upper()}: "
            f"{coverage['covered_records']}/{coverage['source_records']} all-feature records, "
            f"{len(report['profile_comparison'])} compiled profiles; {counts}. "
            f"Inventory {'recorded' if args.record else 'current'}; runtime behavior is not asserted."
        )
        if (
            not args.record
            and not args.check_inventory
            and report["parity_status"] != "declared-complete"
        ):
            print(
                "Full parity requirement FAILED: missing/different declarations or unresolved feature/type proof.",
                file=sys.stderr,
            )
            return 1
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
