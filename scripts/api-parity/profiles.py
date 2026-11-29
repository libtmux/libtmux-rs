"""Compact compiler-produced public feature profiles and associated types."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import tomllib
from pathlib import Path
from types import ModuleType
from typing import Any

DRIVERS = ("libtmux-blocking", "libtmux-tokio")
EVIDENCE = Path("crates/libtmux/docs/api-profiles.json")


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def platform(triple: str) -> str:
    # The physical triple stays in the capture artefact; Linux API captures
    # must compare across the developer and CI host architectures.
    return "linux" if "-linux-" in triple else triple


def ledger_bytes(lines: list[str]) -> bytes:
    return ("\n".join(lines) + "\n").encode()


def source_inputs(root: Path) -> dict[str, str]:
    paths = {root / "Cargo.toml", root / "Cargo.lock", root / "rust-toolchain.toml"}
    for package in (*DRIVERS, "libtmux-core", "libtmux-macros", "libtmux"):
        directory = root / "crates" / package
        paths.add(directory / "Cargo.toml")
        paths.update((directory / "src").rglob("*.rs"))
    paths.add(root / "scripts/public-api/public_api.py")
    return {
        str(path.relative_to(root)): sha(path.read_bytes())
        for path in sorted(paths)
        if path.is_file()
    }


def renderer(root: Path) -> ModuleType:
    path = root / "scripts/public-api/public_api.py"
    if not path.is_file():
        path = Path(__file__).resolve().parents[1] / "public-api/public_api.py"
    spec = importlib.util.spec_from_file_location("parity_public_api", path)
    if spec is None or spec.loader is None:
        raise ValueError("public API extractor could not be loaded")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def associated_types(doc: dict[str, Any], api: ModuleType) -> list[str]:
    index, paths, root = doc["index"], doc["paths"], doc["root"]
    summary = api.lookup(paths, root) or {}
    crate = (summary.get("path") or ["crate"])[0]
    reachable = api.signature_paths(index, paths, api.public_paths(index, root, crate))
    headers = api.explicit_impls(index, paths, reachable)
    result = []
    for item in index.values():
        implementation = item.get("inner", {}).get("impl")
        if not implementation or not implementation.get("trait"):
            continue
        parameters, where = api.render_generics(
            implementation.get("generics") or {}, paths, reachable
        )
        negative = "!" if implementation.get("is_negative") else ""
        header = (
            f"impl{parameters} {negative}{api.render_path(implementation['trait'], paths, reachable)} for "
            f"{api.render_type(implementation['for'], paths, reachable)}{where}"
        )
        if header not in headers:
            continue
        for identifier in implementation.get("items", []):
            child = api.lookup(index, identifier)
            value = (child or {}).get("inner", {}).get("assoc_type")
            if value is not None:
                if value.get("type") is None:
                    raise ValueError(f"associated type has no definition: {header}")
                suffix = api.item_suffix("assoc_type", value, paths, reachable)
                result.append(f"{header} ::type {child['name']}{suffix}")
    if len(result) != len(set(result)):
        raise ValueError("duplicate public associated type definitions")
    return sorted(result)


def encode(lines: list[str], baseline: list[str]) -> dict[str, Any]:
    members = set(lines)
    bits = sum(1 << index for index, line in enumerate(baseline) if line in members)
    return {
        "present": format(bits, "x"),
        "extra": sorted(members - set(baseline)),
        "records": len(lines),
        "sha256": sha(ledger_bytes(lines)),
    }


def decode(record: dict[str, Any], baseline: list[str]) -> list[str]:
    raw = record["present"]
    if not isinstance(raw, str) or not raw or any(char not in "0123456789abcdef" for char in raw):
        raise ValueError("invalid profile presence bitset")
    bits = int(raw, 16)
    if bits >> len(baseline):
        raise ValueError("profile presence bitset exceeds its baseline")
    extra = record["extra"]
    if extra != sorted(set(extra)) or set(extra) & set(baseline):
        raise ValueError("profile exceptions must be sorted, unique and absent from the baseline")
    lines = sorted([line for index, line in enumerate(baseline) if bits & (1 << index)] + extra)
    if len(lines) != record["records"] or sha(ledger_bytes(lines)) != record["sha256"]:
        raise ValueError("profile reconstruction hash or record count differs")
    return lines


def required_profiles(root: Path) -> dict[str, tuple[bool, set[str]]]:
    features = set()
    for package in DRIVERS:
        manifest = tomllib.loads((root / "crates" / package / "Cargo.toml").read_text())
        features.update(manifest.get("features", {}))
    names = features - {"default"}
    result = {
        "no-default": (False, set()),
        "default": (True, set()),
        "all": (False, names),
    }
    result.update({name: (False, {name}) for name in names})
    if {"control-mode", "plan"} <= names:
        result["control-plan"] = (False, {"control-mode", "plan"})
    return result


def validate_profiles(root: Path, captures: list[dict[str, Any]]) -> None:
    names = [entry["name"] for entry in captures]
    if len(names) != len(set(names)):
        raise ValueError("duplicate feature profile name")
    required = required_profiles(root)
    if missing := required.keys() - set(names):
        raise ValueError(f"missing compiled feature profiles: {', '.join(sorted(missing))}")
    for entry in captures:
        if set(entry["drivers"]) != set(DRIVERS):
            raise ValueError(f"profile needs both physical driver captures: {entry['name']}")
        if not isinstance(entry["default_features"], bool) or len(entry["features"]) != len(
            set(entry["features"])
        ):
            raise ValueError(f"invalid feature flags for profile {entry['name']}")
        if entry["name"] in required:
            default, features = required[entry["name"]]
            if (entry["default_features"], set(entry["features"])) != (default, features):
                raise ValueError(
                    f"profile {entry['name']} does not use its required Cargo feature flags"
                )
        if not entry.get("target") or not isinstance(entry["target"], str):
            raise ValueError(f"profile has no captured target: {entry['name']}")


def record(root: Path, path: Path, inventories: dict[str, list[str]]) -> dict[str, Any]:
    capture = json.loads(path.read_bytes())
    entries = capture["profiles"]
    validate_profiles(root, entries)
    api = renderer(root)
    physical = {}
    for profile in entries:
        for package in DRIVERS:
            files = profile["drivers"][package]
            ledger, rustdoc = Path(files["ledger"]), Path(files["rustdoc"])
            if not ledger.is_absolute():
                ledger = path.parent / ledger
            if not rustdoc.is_absolute():
                rustdoc = path.parent / rustdoc
            data = ledger.read_bytes()
            lines = data.decode().splitlines()
            if lines != sorted(set(lines)) or not lines or data != ledger_bytes(lines):
                raise ValueError(f"profile ledger must contain sorted, unique LF records: {ledger}")
            document = json.loads(rustdoc.read_bytes())
            if api.surface(str(rustdoc)) != lines:
                raise ValueError(
                    f"profile ledger does not match its physical rustdoc capture: {ledger}"
                )
            root_item = api.lookup(document["index"], document["root"])
            if root_item["name"] != package.replace("-", "_"):
                raise ValueError(f"profile rustdoc belongs to another crate: {rustdoc}")
            target = document.get("target", {}).get("triple")
            if target != profile["target"]:
                raise ValueError(f"profile target disagrees with rustdoc: {rustdoc}")
            physical[profile["name"], package] = (lines, associated_types(document, api))
    all_types = {}
    for package in DRIVERS:
        all_lines, all_types[package] = physical["all", package]
        if all_lines != inventories[package]:
            raise ValueError(f"all profile does not reproduce the checked-in {package} baseline")
    compact = []
    for profile in sorted(entries, key=lambda entry: entry["name"]):
        drivers = {}
        for package in DRIVERS:
            lines, types = physical[profile["name"], package]
            drivers[package] = {
                "declarations": encode(lines, inventories[package]),
                "associated_types": encode(types, all_types[package]),
            }
        compact.append(
            {
                "name": profile["name"],
                "default_features": profile["default_features"],
                "features": sorted(profile["features"]),
                "target": platform(profile["target"]),
                "drivers": drivers,
            }
        )
    return {
        "schema_version": 1,
        "scope": "Exact declared coverage in the captured Cargo feature profiles; runtime behaviour is separate.",
        "source_inputs": source_inputs(root),
        "baselines": {
            package: {
                "sha256": sha(ledger_bytes(inventories[package])),
                "records": len(inventories[package]),
                "associated_types": all_types[package],
            }
            for package in DRIVERS
        },
        "profiles": compact,
    }


def load(root: Path, inventories: dict[str, list[str]]) -> tuple[dict[str, Any] | None, list[str]]:
    path = root / EVIDENCE
    if not path.is_file():
        features = required_profiles(root)
        if len(features) == 3 and not any(
            "impl Stream " in line or "impl Iterator " in line
            for package in DRIVERS
            for line in inventories[package]
        ):
            return None, []
        return None, [
            "Compiled per-declaration feature profiles and associated types are not recorded."
        ]
    data = json.loads(path.read_bytes())
    if data.get("schema_version") != 1 or data["source_inputs"] != source_inputs(root):
        raise ValueError("compiled profile source inputs changed; recapture before claiming parity")
    validate_profiles(root, data["profiles"])
    for package in DRIVERS:
        baseline = data["baselines"][package]
        if baseline["sha256"] != sha(ledger_bytes(inventories[package])) or baseline[
            "records"
        ] != len(inventories[package]):
            raise ValueError(f"compiled profile baseline changed: {package}")
        if baseline["associated_types"] != sorted(set(baseline["associated_types"])):
            raise ValueError("associated type baseline must be sorted and unique")
    for entry in data["profiles"]:
        for package in DRIVERS:
            evidence = entry["drivers"][package]
            declarations = decode(evidence["declarations"], inventories[package])
            types = decode(
                evidence["associated_types"], data["baselines"][package]["associated_types"]
            )
            if entry["name"] == "all" and declarations != inventories[package]:
                raise ValueError("all profile is missing baseline declarations")
            for definition in types:
                implementation, marker, _ = definition.partition(" ::type ")
                if not marker or implementation not in declarations:
                    raise ValueError("associated type has no captured public implementation")
            for declaration in declarations:
                if declaration.startswith(("impl Iterator for ", "impl Stream for ")) and not any(
                    line.startswith(declaration + " ::type Item = ") for line in types
                ):
                    raise ValueError(
                        f"iteration implementation has no captured Item type: {declaration}"
                    )
    return data, []


def expanded(data: dict[str, Any], inventories: dict[str, list[str]]) -> list[dict[str, Any]]:
    return [
        {
            "name": profile["name"],
            "target": profile["target"],
            "drivers": {
                package: {
                    "declarations": decode(
                        profile["drivers"][package]["declarations"], inventories[package]
                    ),
                    "associated_types": decode(
                        profile["drivers"][package]["associated_types"],
                        data["baselines"][package]["associated_types"],
                    ),
                }
                for package in DRIVERS
            },
        }
        for profile in data["profiles"]
    ]
