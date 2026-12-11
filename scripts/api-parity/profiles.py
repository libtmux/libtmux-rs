"""Compact compiler-produced public feature profiles and associated types."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import tomllib
from pathlib import Path
from types import ModuleType
from typing import Any

from inventory import CLIENTS, FACADE, Names, declaration_kind, declaration_path, namespace, split

EVIDENCE = Path("crates/libtmux/docs/api-profiles.json")
SOURCE_PACKAGES = ("libtmux-core", "libtmux-macros", FACADE)
ProfileFlags = tuple[bool, set[str]]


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
    for package in SOURCE_PACKAGES:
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
    reachable = api.signature_paths(index, paths, api.public_paths(index, root, crate, paths))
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


def cargo_features(root: Path) -> dict[str, list[str]]:
    manifest = tomllib.loads((root / "crates" / FACADE / "Cargo.toml").read_text())
    return manifest.get("features", {})


def required_profiles(root: Path) -> dict[str, ProfileFlags]:
    """The mixed profiles that compare the two clients' declarations.

    A driver module exists only when its feature is on, so a profile with no
    client would leave one side of the comparison empty. The default features
    hold the blocking client; `tokio` is added to them.
    """
    names = cargo_features(root).keys() - {"default"}
    clients = set(CLIENTS)
    result = {
        "no-default": (False, clients),
        "default": (True, {"tokio"}),
        "all": (False, names),
    }
    result.update({name: (False, clients | {name}) for name in names - clients})
    if {"control-mode", "plan"} <= names:
        result["control-plan"] = (False, clients | {"control-mode", "plan"})
    return result


def feature_closure(definitions: dict[str, list[str]], feature: str) -> set[str]:
    enabled = {feature}
    pending = [feature]
    while pending:
        additions = (definitions.keys() & definitions.get(pending.pop(), [])) - enabled
        enabled.update(additions)
        pending.extend(additions)
    return enabled


def single_client_profiles(
    root: Path, mixed: dict[str, ProfileFlags]
) -> tuple[dict[str, ProfileFlags], dict[str, tuple[str, str]]]:
    """Additional Cargo profiles and each single client's mixed counterpart."""
    definitions = cargo_features(root)
    clients = set(CLIENTS)
    capabilities = {
        feature
        for feature in definitions.keys() - clients - {"default"}
        if feature_closure(definitions, feature).isdisjoint(clients | {"default"})
    }
    groups = {
        name: features - clients
        for name, (defaults, features) in mixed.items()
        if not defaults and name != "all" and (features - clients) <= capabilities
    }
    for name, features in (
        ("capabilities/default", feature_closure(definitions, "default") & capabilities),
        ("capabilities/all", capabilities),
    ):
        if features not in groups.values():
            groups[name] = features
    extra = {}
    pairs = {}
    for name, features in groups.items():
        if name not in mixed:
            extra[name] = (False, features | clients)
        for client in CLIENTS:
            single = f"{name}/{client}-only"
            extra[single] = (False, features | {client})
            pairs[single] = (name, client)
    return extra, pairs


def validate_profiles(captures: list[dict[str, Any]], required: dict[str, ProfileFlags]) -> None:
    names = [entry["name"] for entry in captures]
    if len(names) != len(set(names)):
        raise ValueError("duplicate feature profile name")
    if missing := required.keys() - set(names):
        raise ValueError(f"missing compiled feature profiles: {', '.join(sorted(missing))}")
    for entry in captures:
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


def check_client_exports(name: str, lines: list[str], clients: set[str]) -> None:
    for client in CLIENTS:
        module = namespace(client)
        if (f"module {module}" in lines) != (client in clients):
            expected = "export" if client in clients else "omit"
            raise ValueError(f"profile {name} must {expected} the {module} module")
    root = f"{FACADE}::Server"
    exports = [line for line in lines if declaration_path(line) == root]
    alias = f"struct {root} = {namespace('blocking')}::Server"
    if exports != ([alias] if "blocking" in clients else []):
        expected = (
            f"export {root} as {namespace('blocking')}::Server"
            if "blocking" in clients
            else f"omit {root}"
        )
        raise ValueError(f"profile {name} must {expected}")


def comparable_records(lines: list[str], types: list[str], client: str) -> dict[str, str]:
    names = Names(lines)
    result = {}
    for line in split(lines)[client] + split(types)[client]:
        kind = declaration_kind(line)
        # Keep the exported path, even when it aliases a type with another public path.
        prefix = "" if kind == "impl" else f"{kind} {declaration_path(line)}"
        result[prefix + names.resolve(line[len(prefix) :])] = line
    return result


def check_single_client_profiles(
    physical: dict[str, tuple[list[str], list[str], str]], pairs: dict[str, tuple[str, str]]
) -> None:
    for single, (mixed, client) in sorted(pairs.items()):
        single_lines, single_types, single_target = physical[single]
        mixed_lines, mixed_types, mixed_target = physical[mixed]
        if single_target != mixed_target:
            raise ValueError(f"profiles {single} and {mixed} must use the same target")
        check_client_exports(single, single_lines, {client})
        check_client_exports(mixed, mixed_lines, set(CLIENTS))
        actual = comparable_records(single_lines, single_types, client)
        expected = comparable_records(mixed_lines, mixed_types, client)
        changes = [f"  missing {expected[key]}" for key in sorted(expected.keys() - actual.keys())]
        changes.extend(f"  extra {actual[key]}" for key in sorted(actual.keys() - expected.keys()))
        if changes:
            raise ValueError("\n".join([f"profile {single} differs from {mixed}", *changes]))


def record(root: Path, path: Path, baseline: list[str]) -> dict[str, Any]:
    """Check each physical capture, then keep what the two clients' subtrees show."""
    capture = json.loads(path.read_bytes())
    entries = capture["profiles"]
    required = required_profiles(root)
    extra, pairs = single_client_profiles(root, required)
    validate_profiles(entries, required | extra)
    api = renderer(root)
    physical = {}
    for profile in entries:
        ledger, rustdoc = Path(profile["ledger"]), Path(profile["rustdoc"])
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
        if root_item["name"] != FACADE:
            raise ValueError(f"profile rustdoc belongs to another crate: {rustdoc}")
        target = document.get("target", {}).get("triple")
        if target != profile["target"]:
            raise ValueError(f"profile target disagrees with rustdoc: {rustdoc}")
        physical[profile["name"]] = (lines, associated_types(document, api), target)
    check_single_client_profiles(physical, pairs)
    all_lines, all_types, _ = physical["all"]
    if all_lines != baseline:
        raise ValueError(f"all profile does not reproduce the checked-in {FACADE} baseline")
    baselines = split(baseline)
    baseline_types = split(all_types)
    compact = []
    for profile in sorted(entries, key=lambda entry: entry["name"]):
        if profile["name"] in extra:
            continue
        lines, types, _ = physical[profile["name"]]
        parts, kinds = split(lines), split(types)
        compact.append(
            {
                "name": profile["name"],
                "default_features": profile["default_features"],
                "features": sorted(profile["features"]),
                "target": platform(profile["target"]),
                "clients": {
                    client: {
                        "declarations": encode(parts[client], baselines[client]),
                        "associated_types": encode(kinds[client], baseline_types[client]),
                    }
                    for client in CLIENTS
                },
            }
        )
    return {
        "schema_version": 2,
        "scope": "Exact declared coverage in the captured Cargo feature profiles; runtime behaviour is separate.",
        "source_inputs": source_inputs(root),
        "baselines": {
            client: {
                "sha256": sha(ledger_bytes(baselines[client])),
                "records": len(baselines[client]),
                "associated_types": baseline_types[client],
            }
            for client in CLIENTS
        },
        "profiles": compact,
    }


def load(root: Path, clients: dict[str, list[str]]) -> tuple[dict[str, Any] | None, list[str]]:
    path = root / EVIDENCE
    if not path.is_file():
        # A manifest with no feature to switch and no iteration impl has only
        # the all-features ledger to compare, which the inventory already is.
        if len(required_profiles(root)) == 3 and not any(
            "impl Stream " in line or "impl Iterator " in line
            for client in CLIENTS
            for line in clients[client]
        ):
            return None, []
        return None, [
            "Compiled per-declaration feature profiles and associated types are not recorded."
        ]
    data = json.loads(path.read_bytes())
    if data.get("schema_version") != 2 or data["source_inputs"] != source_inputs(root):
        raise ValueError("compiled profile source inputs changed; recapture before claiming parity")
    validate_profiles(data["profiles"], required_profiles(root))
    for client in CLIENTS:
        baseline = data["baselines"][client]
        if baseline["sha256"] != sha(ledger_bytes(clients[client])) or baseline["records"] != len(
            clients[client]
        ):
            raise ValueError(f"compiled profile baseline changed: {client}")
        if baseline["associated_types"] != sorted(set(baseline["associated_types"])):
            raise ValueError("associated type baseline must be sorted and unique")
    for entry in data["profiles"]:
        for client in CLIENTS:
            evidence = entry["clients"][client]
            declarations = decode(evidence["declarations"], clients[client])
            types = decode(
                evidence["associated_types"], data["baselines"][client]["associated_types"]
            )
            if entry["name"] == "all" and declarations != clients[client]:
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


def expanded(data: dict[str, Any], clients: dict[str, list[str]]) -> list[dict[str, Any]]:
    return [
        {
            "name": profile["name"],
            "target": profile["target"],
            "clients": {
                client: {
                    "declarations": decode(
                        profile["clients"][client]["declarations"], clients[client]
                    ),
                    "associated_types": decode(
                        profile["clients"][client]["associated_types"],
                        data["baselines"][client]["associated_types"],
                    ),
                }
                for client in CLIENTS
            },
        }
        for profile in data["profiles"]
    ]
