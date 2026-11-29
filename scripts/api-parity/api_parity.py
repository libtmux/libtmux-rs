#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Record and check the declared native blocking/Tokio API parity inventory.

    api_parity.py --record
    api_parity.py --check-inventory
    api_parity.py --require-parity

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

PACKAGES = ("libtmux-core", "libtmux-blocking", "libtmux-tokio", "libtmux")
DRIVERS = ("libtmux-blocking", "libtmux-tokio")
JSON_REPORT = Path("crates/libtmux/docs/api-parity.json")
MARKDOWN_REPORT = Path("crates/libtmux/docs/api-parity.md")
MAPPINGS = Path("scripts/api-parity/mappings.json")
KINDS = frozenset(
    [
        "assoc_const",
        "assoc_type",
        "constant",
        "enum",
        "function",
        "impl",
        "module",
        "struct",
        "struct_field",
        "trait",
        "type_alias",
        "use",
        "variant",
        "proc_macro",
        "macro",
        "union",
        "primitive",
    ]
)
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


def declaration_kind(line: str) -> str:
    kind = "impl" if line.startswith(("impl ", "impl<")) else line.split(" ", 1)[0]
    if kind not in KINDS:
        raise ValueError(f"unknown public inventory record: {line}")
    return kind


def declaration_path(line: str) -> str:
    kind = declaration_kind(line)
    if kind == "impl":
        if " for " not in line:
            raise ValueError(f"trait implementation has no target: {line}")
        target = line.rsplit(" for ", 1)[1]
        match = re.search(r"libtmux(?:_core|_blocking|_tokio)?::[\w:]+", target)
        if not match:
            match = re.search(r"libtmux(?:_core|_blocking|_tokio)?::[\w:]+", line)
        if not match:
            raise ValueError(f"trait implementation has no native target: {line}")
        return match[0]
    body = line.split(" ", 1)[1].split(": ", 1)[0].split(" = ", 1)[0]
    return body.split("<", 1)[0].split(" where ", 1)[0].rstrip(":")


def owner_and_name(line: str) -> tuple[str, str]:
    path = declaration_path(line)
    parts = path.split("::")[1:]
    return (parts[-2], parts[-1]) if len(parts) > 1 else (parts[0], parts[0])


def group_for(line: str) -> str:
    path = declaration_path(line)
    parts = path.split("::")[1:]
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


def aliases(lines: list[str]) -> dict[str, str]:
    result = {}
    for line in lines:
        if " = " not in line or declaration_kind(line) == "impl":
            continue
        public, target = line.split(" = ", 1)
        if target.startswith("libtmux_core::"):
            result[declaration_path(public)] = target
    return result


def normalise(line: str, package: str, exported: dict[str, str]) -> str:
    # Resolve shared aliases before replacing only the driver namespace.
    for public, target in sorted(exported.items(), key=lambda item: -len(item[0])):
        line = re.sub(rf"(?<![\w:]){re.escape(public)}(?!\w)", lambda _, value=target: value, line)
    namespace = package.replace("-", "_")
    line = line.replace(f"{namespace}::", "driver::")
    if package == "libtmux-blocking" and not line.startswith(("impl ", "impl<")):
        for name, target in BLOCKING_IMPORTS.items():
            line = re.sub(rf"(?<![\w:]){name}(?![\w:])", lambda _, value=target: value, line)
    return parameter_names(line)


def parameter_names(line: str) -> str:
    """Argument labels do not participate in a Rust function's call contract."""
    found = re.search(r"\bfn\b", line)
    if not found:
        return line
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
        return line
    arguments = []
    at = start + 1
    for index in range(at, len(line)):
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


def record_key(line: str, package: str) -> str:
    namespace = package.replace("-", "_")
    if declaration_kind(line) == "impl":
        return line.replace(f"{namespace}::", "driver::")
    return f"{declaration_kind(line)} {declaration_path(line).removeprefix(namespace + '::')}"


def output_type(line: str | None) -> str | None:
    if line is None or declaration_kind(line) != "function" or ": " not in line:
        return None
    return line.split(" -> ", 1)[1] if " -> " in line else "()"


def compare_record(
    blocking: str | None, tokio: str | None, exports: dict[str, dict[str, str]]
) -> str:
    if blocking is None:
        return "missing-blocking"
    if tokio is None:
        return "missing-tokio"
    left = normalise(blocking, DRIVERS[0], exports[DRIVERS[0]])
    right = normalise(tokio, DRIVERS[1], exports[DRIVERS[1]])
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


def checked_mappings(
    root: Path, inventories: dict[str, list[str]]
) -> tuple[dict[str, dict[str, Any]], str]:
    """Validate individual mappings; no prefix or missing-counterpart waiver exists."""
    path = root / MAPPINGS
    data = path.read_bytes()
    policy = json.loads(data)
    if set(policy) != {"schema_version", "mappings"} or policy["schema_version"] != 1:
        raise ValueError("unsupported parity mapping schema")
    root_manifest = tomllib.loads((root / "Cargo.toml").read_text())
    core_dependency = (
        root_manifest.get("workspace", {}).get("dependencies", {}).get("libtmux-core", {})
    )
    same_core = core_dependency.get("path") == "crates/libtmux-core" and all(
        tomllib.loads((root / "crates" / package / "Cargo.toml").read_text())
        .get("dependencies", {})
        .get("libtmux-core", {})
        .get("workspace")
        is True
        for package in (*DRIVERS, "libtmux")
    )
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
        for package, side in zip(DRIVERS, ("blocking", "tokio"), strict=True):
            for declaration in entry[side]:
                if declaration not in inventories[package]:
                    raise ValueError(
                        f"stale or missing {side} declaration in mapping {entry['id']}"
                    )
                if declaration in mapped:
                    raise ValueError(f"declaration mapped twice: {declaration}")
                present.append((package, declaration))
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
            if not same_core or facade not in inventories["libtmux"] or " = " not in facade:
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
                if not any(
                    declaration_path(line) == public_origin for line in inventories[PACKAGES[0]]
                ):
                    raise ValueError("shared module route does not prove a public core path")
            for _, declaration in present:
                if " = " not in declaration or declaration.split(" = ", 1)[1] != origin:
                    raise ValueError("shared mapping is not the same Cargo-origin alias")
            status = "verified-shared-core"
        elif kind == "runtime-policy":
            allowed = {"RequestOptions", "RequestTimeout", "CancellationToken"}
            companions = {
                "capture_with",
                "generation_with",
                "new_session_with",
                "observe_pane_with",
                "snapshots_with",
                "send_with",
                "attach_with_options",
            }
            for package, declaration in present:
                _owner, name = owner_and_name(declaration)
                root_name = declaration_path(declaration).split("::")[1]
                if package != DRIVERS[0] or (root_name not in allowed and name not in companions):
                    raise ValueError("runtime policy cannot waive a domain API")
            for counterpart in entry.get("counterparts", []):
                if counterpart not in inventories[DRIVERS[1]]:
                    raise ValueError("blocking policy companion has no actual Tokio operation")
            if any(
                declaration_path(line).split("::")[1] not in allowed for _, line in present
            ) and not entry.get("counterparts"):
                raise ValueError("runtime policy companion needs an actual counterpart")
            status = "runtime-specific"
        elif kind == "runtime-scheduling":
            for package, declaration in present:
                target = declaration_path(declaration)
                if package != DRIVERS[1] or not (
                    target.startswith("libtmux_tokio::test::RetryTimeout")
                    or target == "libtmux_tokio::test::retry_until"
                ):
                    raise ValueError(
                        "runtime scheduling cannot waive a domain API or whole test module"
                    )
            status = "runtime-specific"
        elif kind == "runtime-interface":
            for package, declaration in present:
                if not declaration.startswith(
                    ("impl Stream for ", "impl Iterator for ", "impl FusedIterator for ")
                ):
                    raise ValueError("runtime interface is not a standard iteration trait")
                relative = declaration_path(declaration).removeprefix(
                    package.replace("-", "_") + "::"
                )
                if not all(
                    f"struct {driver.replace('-', '_')}::{relative}" in inventories[driver]
                    for driver in DRIVERS
                ):
                    raise ValueError("runtime interface has no actual object in both clients")
            status = "runtime-specific"
        elif kind == "iterator-adapter":
            blocking = entry["blocking"]
            tokio = entry["tokio"]
            expected = "impl Iterator for libtmux_blocking::control::ControlEvents"
            receive = next(
                (
                    line
                    for line in inventories[DRIVERS[0]]
                    if line.startswith(
                        "function libtmux_blocking::control::ControlEvents::next_event:"
                    )
                ),
                "",
            )
            if (
                blocking != [expected]
                or len(tokio) != 1
                or declaration_path(tokio[0])
                != "libtmux_tokio::control::ControlEvents::next_notice"
                or output_type(tokio[0])
                != "Option<Result<libtmux_tokio::control::ControlNotice, libtmux_tokio::Error>>"
            ):
                raise ValueError("iterator adapter has no matching fallible notice payload")
            if (
                output_type(receive)
                != "Result<Option<libtmux_blocking::control::ControlNotice>, libtmux_blocking::control::ControlError>"
            ):
                raise ValueError("blocking iterator receive payload changed")
            if not all(
                aliases(inventories[driver]).get(
                    f"{driver.replace('-', '_')}::control::ControlNotice"
                )
                == "libtmux_core::control::ControlNotice"
                for driver in DRIVERS
            ):
                raise ValueError("iterator adapter notices have different Cargo types")
            source = (root / "crates/libtmux-blocking/src/control.rs").read_text()
            if (
                "type Item = Result<ControlNotice, ControlError>;" not in source
                or "self.next_event().transpose()" not in source
            ):
                raise ValueError("iterator adapter implementation evidence changed")
            status = "verified-adapter"
        elif kind == "closure-adapter":
            if len(entry["blocking"]) != 1 or len(entry["tokio"]) != 1:
                raise ValueError("closure adapter needs one actual callable on each side")
            signatures = []
            for package, declaration in present:
                if not declaration.startswith("function ") or ": " not in declaration:
                    raise ValueError("closure adapter is not a callable")
                signature = normalise(
                    declaration.split(": ", 1)[1], package, aliases(inventories[package])
                )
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
    captured: dict[str, Any], inventories: dict[str, list[str]], mappings: dict[str, dict[str, Any]]
) -> list[dict[str, Any]]:
    result = []
    accepted = {"matching", "runtime-async-only"}
    for profile in profile_evidence.expanded(captured, inventories):
        declarations = {package: profile["drivers"][package]["declarations"] for package in DRIVERS}
        exports = {package: aliases(declarations[package]) for package in DRIVERS}
        native = {record_key(line, DRIVERS[0]): line for line in declarations[DRIVERS[0]]}
        gaps = []
        for line in declarations[DRIVERS[1]]:
            counterpart = native.get(record_key(line, DRIVERS[1]))
            status = compare_record(counterpart, line, exports)
            mapping = mappings.get(line)
            if status not in accepted and not (
                mapping
                and set(mapping["_blocking"]) <= set(declarations[DRIVERS[0]])
                and (counterpart is None or mapping["kind"] == "closure-adapter")
            ):
                gaps.append({"tokio": line, "blocking": counterpart, "status": status})
        native_types = {}
        for line in profile["drivers"][DRIVERS[0]]["associated_types"]:
            header, _, definition = line.partition(" ::type ")
            name, _, suffix = definition.partition(" = ")
            native_types[normalise(header, DRIVERS[0], exports[DRIVERS[0]]), name] = normalise(
                suffix, DRIVERS[0], exports[DRIVERS[0]]
            )
        type_gaps = []
        for line in profile["drivers"][DRIVERS[1]]["associated_types"]:
            header, _, definition = line.partition(" ::type ")
            name, _, suffix = definition.partition(" = ")
            key = normalise(header, DRIVERS[1], exports[DRIVERS[1]])
            if key.startswith("impl Stream "):
                key = key.replace("impl Stream ", "impl Iterator ", 1)
            expected = normalise(suffix, DRIVERS[1], exports[DRIVERS[1]])
            actual = native_types.get((key, name))
            if actual != expected:
                type_gaps.append({"tokio": line, "blocking_definition": actual})
        result.append(
            {
                "profile": profile["name"],
                "platform": profile["target"],
                "tokio_records": len(declarations[DRIVERS[1]]),
                "blocking_records": len(declarations[DRIVERS[0]]),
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
    compiled_profiles, profile_issues = profile_evidence.load(root, inventories)
    exports = {package: aliases(inventories[package]) for package in DRIVERS}
    mappings, mapping_digest = checked_mappings(root, inventories)
    profile_checks = (
        [] if compiled_profiles is None else profile_gaps(compiled_profiles, inventories, mappings)
    )
    sides = {
        package: {record_key(line, package): line for line in inventories[package]}
        for package in DRIVERS
    }
    for package in DRIVERS:
        if len(sides[package]) != len(inventories[package]):
            raise ValueError(f"colliding public record keys in {package}")
    groups: dict[str, dict[str, Any]] = defaultdict(
        lambda: {"shared_core": [], "facade": [], "drivers": []}
    )
    for package, field in ((PACKAGES[0], "shared_core"), (PACKAGES[3], "facade")):
        for line in inventories[package]:
            groups[group_for(line)][field].append(line)
    statuses: Counter[str] = Counter()
    raw_statuses: Counter[str] = Counter()
    capability_counts: Counter[str] = Counter()
    for key in sorted(sides[DRIVERS[0]].keys() | sides[DRIVERS[1]].keys()):
        left = sides[DRIVERS[0]].get(key)
        right = sides[DRIVERS[1]].get(key)
        raw_status = compare_record(left, right, exports)
        raw_statuses[raw_status] += 1
        verified = [mappings[line] for line in (left, right) if line in mappings]
        status = verified[0]["status"] if verified else raw_status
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
    feature_rows = []
    for name in sorted(
        features[DRIVERS[0]]["definitions"].keys() | features[DRIVERS[1]]["definitions"].keys()
    ):
        left = features[DRIVERS[0]]["definitions"].get(name)
        right = features[DRIVERS[1]]["definitions"].get(name)
        status = "present-both" if left != right else "same-routing"
        if name == "default" and left != right:
            status = "different-default-profile"
        if left is None:
            status = "missing-blocking"
        elif right is None:
            status = "missing-tokio"
        feature_rows.append({"feature": name, "status": status, "blocking": left, "tokio": right})
    unresolved = profile_issues.copy()
    if any(
        profile["uncovered"] or profile["associated_type_differences"] for profile in profile_checks
    ):
        unresolved.append(
            "One or more compiled profiles have uncovered declarations or different associated types."
        )
    if compiled_profiles is None and any(
        line.startswith(("impl Iterator ", "impl Stream "))
        for package in DRIVERS
        for line in inventories[package]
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
    )
    gaps = sum(count for status, count in statuses.items() if status not in compatible)
    feature_gaps = sum(
        row["status"] not in ("same-routing", "present-both") for row in feature_rows
    )
    coverage = {}
    for package in PACKAGES:
        if package in DRIVERS:
            side = "blocking" if package == DRIVERS[0] else "tokio"
            recorded = [
                row[side]
                for group in groups.values()
                for row in group["drivers"]
                if row[side] is not None
            ]
        else:
            field = "shared_core" if package == PACKAGES[0] else "facade"
            recorded = [line for group in groups.values() for line in group[field]]
        if Counter(recorded) != Counter(inventories[package]):
            raise ValueError(f"grouped coverage is not exact for {package}")
        coverage[package] = len(recorded)
    callable_owners = {}
    for package in DRIVERS:
        owners: dict[str, list[str]] = defaultdict(list)
        for line in inventories[package]:
            if declaration_kind(line) == "function" and ": " in line:
                relative = declaration_path(line).removeprefix(package.replace("-", "_") + "::")
                owner, _, name = relative.rpartition("::")
                owners[owner].append(name)
        callable_owners[package] = dict(sorted(owners.items()))
    return {
        "schema_version": 1,
        "scope": "checked-in declared public surface; behavior equivalence is not inferred",
        "parity_status": "incomplete"
        if gaps or feature_gaps or unresolved
        else "declared-complete",
        "inputs": inputs,
        "mapping_policy": {"path": str(MAPPINGS), "sha256": mapping_digest},
        "coverage": coverage,
        "driver_status_counts": dict(sorted(statuses.items())),
        "raw_driver_record_counts": dict(sorted(raw_statuses.items())),
        "declared_function_counts": dict(sorted(capability_counts.items())),
        "callable_owners": callable_owners,
        "count_definitions": {
            "raw_driver_record_counts": "Every driver path/declaration record, including aliases, fields, traits and variants; not a count of operations.",
            "driver_status_counts": "Raw rows after individually checked shared-type, runtime-policy and adapter mappings; original declarations/status are retained.",
            "declared_function_counts": "Only callable function records, excluding re-export-only function records; getters/builders are still distinct calls, not distinct tmux commands.",
            "shared_core": "Pure shared definitions counted once in their defining crate, not alleged to be missing from either backend.",
        },
        "unresolved_proofs": unresolved,
        "runtime_allowance": "Only async fn versus fn with otherwise equal normalised declarations is automatic; no missing domain API is waived.",
        "features": features,
        "feature_comparison": feature_rows,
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

    lines = [
        "# Blocking and Tokio public API parity",
        "",
        f"Declared parity status: **{report['parity_status'].upper()}**.",
        "",
        *wrap(
            "This inventory checks every recorded public declaration. A current inventory does not prove full API or runtime behaviour parity."
        ),
        "",
        "## Scope and counts",
        "",
        *wrap(
            "A record is an exported path, declaration, field, variant or trait implementation. It is not a distinct operation. Re-exports can expose the same Cargo type through different paths; getters and builder setters are distinct calls, but do not each represent a tmux command."
        ),
        "",
        "| Package | Public records |",
        "| --- | ---: |",
        *(f"| `{package}` | {count} |" for package, count in report["coverage"].items()),
        "",
        "| Raw driver comparison | Records |",
        "| --- | ---: |",
        *(
            f"| {status} | {count} |"
            for status, count in report["raw_driver_record_counts"].items()
        ),
        "",
        *wrap(
            "The next table applies individual positive mappings for shared Cargo types, runtime policy and native iteration adapters. Each row retains its raw status and exact declarations in the JSON. No namespace is exempted."
        ),
        "",
        "| Reviewed comparison | Records | Declared callable records |",
        "| --- | ---: | ---: |",
        *(
            f"| {status} | {count} | {report['declared_function_counts'].get(status, 0)} |"
            for status, count in report["driver_status_counts"].items()
        ),
        "",
        *wrap(
            "Callable records exclude re-export-only function paths. The following owner groups help distinguish missing object workflows from path differences. Same-name calls can still have different inputs, outputs or errors."
        ),
        "",
        "| Owner | Blocking calls | Tokio calls | Same names |",
        "| --- | ---: | ---: | ---: |",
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
        left = set(owners[DRIVERS[0]].get(owner, []))
        right = set(owners[DRIVERS[1]].get(owner, []))
        lines.append(f"| `{owner}` | {len(left)} | {len(right)} | {len(left & right)} |")
    lines += [
        "",
        "## Grouped surface",
        "",
        *wrap(
            "Shared core and facade records are included once in their defining inventories. Driver gap columns below exclude verified common-root re-exports and runtime mappings; they still count declarations rather than capabilities."
        ),
        "",
        "| Group | Shared core | Facade | Missing blocking | Missing Tokio | Different declarations |",
        "| --- | ---: | ---: | ---: | ---: | ---: |",
    ]
    for name, group in report["groups"].items():
        counts = Counter(row["status"] for row in group["drivers"])
        lines.append(
            f"| {name} | {len(group['shared_core'])} | {len(group['facade'])} | {counts['missing-blocking']} | {counts['missing-tokio']} | {counts['declaration-difference']} |"
        )
    lines += [
        "",
        *wrap(
            "For example, core Plan declarations are available through the common facade, while blocking Server::run_plan is absent. A shared Plan type does not supply plan execution. The same distinction applies to snapshot types versus live object methods, and to ControlNotice versus subscriptions or per-pane output iteration."
        ),
        "",
        "## Feature gates and proof limits",
        "",
    ]
    for proof in report["unresolved_proofs"]:
        lines += [*wrap(proof), ""]
    lines += [
        *wrap(
            "Exact Cargo feature definitions, forwarding and source cfg directive fingerprints are in [the JSON inventory](api-parity.json). Source directives detect feature changes; they are not a compiled minimal-feature matrix."
        ),
        "",
        "| Feature | Comparison |",
        "| --- | --- |",
        *(f"| `{row['feature']}` | {row['status']} |" for row in report["feature_comparison"]),
        "",
        *wrap(report["runtime_allowance"]),
        "",
        *wrap(
            "The ControlEvents iterator mapping verifies the shared notice payload and synchronous receive adapter. It does not equate native error hierarchies or shutdown ownership: those declarations remain visible separately. Tokio scheduling and blocking timeout/cancellation types are mapped individually, with source evidence."
        ),
        "",
        "## Missing blocking callable paths",
        "",
        *wrap(
            "These are declared Tokio calls without a blocking counterpart after the positive mappings. This includes accessors and builder methods; the count is not a count of native commands."
        ),
        "",
    ]
    missing: dict[str, list[str]] = defaultdict(list)
    for group in report["groups"].values():
        for row in group["drivers"]:
            if (
                row["status"] == "missing-blocking"
                and row["tokio"].startswith("function ")
                and ": " in row["tokio"]
            ):
                path = declaration_path(row["tokio"]).removeprefix("libtmux_tokio::")
                owner, _, method = path.rpartition("::")
                missing[owner].append(method)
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
            "`just api-parity-inventory-check` verifies exact grouping, input fingerprints and current reports. It explicitly reports incomplete parity."
        ),
        "",
        *wrap(
            "`just api-parity-check` additionally requires complete declarations, feature routing and profile/type proof. It fails while any gap remains. CI runs the strict check after checking the public API baselines against rustdoc."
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
            inventories = {package: read_inventory(args.root, package)[0] for package in DRIVERS}
            captured = profile_evidence.record(
                args.root, args.record_profiles or args.check_profiles, inventories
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
        print(
            f"Declared API parity {report['parity_status'].upper()}: {counts}. Inventory {'recorded' if args.record else 'current'}; behavior parity is not asserted."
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
