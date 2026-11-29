from __future__ import annotations

import json
from pathlib import Path

import api_parity as api
import profiles
import pytest


def document(package: str) -> dict:
    namespace = package.replace("-", "_")
    generics = {"params": [], "where_predicates": []}
    return {
        "root": 0,
        "target": {"triple": "aarch64-unknown-linux-gnu"},
        "paths": {
            "0": {"path": [namespace], "kind": "module"},
            "1": {"path": [namespace, "Server"], "kind": "struct"},
            "9": {"path": ["core", "iter", "Iterator"], "kind": "trait"},
        },
        "index": {
            "0": {
                "id": 0,
                "name": namespace,
                "visibility": "public",
                "inner": {"module": {"items": [1]}},
            },
            "1": {
                "id": 1,
                "name": "Server",
                "visibility": "public",
                "inner": {"struct": {"kind": "unit", "generics": generics}},
            },
            "2": {
                "id": 2,
                "visibility": "default",
                "inner": {
                    "impl": {
                        "trait": {"path": "Iterator", "id": 9},
                        "for": {"resolved_path": {"path": "Server", "id": 1}},
                        "generics": generics,
                        "items": [3],
                        "is_synthetic": False,
                        "blanket_impl": None,
                    }
                },
            },
            "3": {
                "id": 3,
                "name": "Item",
                "visibility": "default",
                "inner": {
                    "assoc_type": {
                        "generics": generics,
                        "bounds": [],
                        "type": {"primitive": "u8"},
                    }
                },
            },
        },
    }


def captures(root: Path) -> tuple[Path, dict[str, list[str]]]:
    (root / "Cargo.toml").write_text("[workspace]\n")
    extractor = profiles.renderer(root)
    inventories = {}
    entries = []
    for name, default in (("no-default", False), ("default", True), ("all", False)):
        drivers = {}
        for package in profiles.DRIVERS:
            directory = root / "crates" / package
            (directory / "src").mkdir(parents=True, exist_ok=True)
            (directory / "src/lib.rs").write_text("pub struct Server;\n")
            (directory / "Cargo.toml").write_text(
                f'[package]\nname = "{package}"\n[features]\ndefault = []\n'
            )
            raw = root / f"{name}-{package}.json"
            raw.write_text(json.dumps(document(package)))
            lines = extractor.surface(str(raw))
            (directory / "docs").mkdir(exist_ok=True)
            (directory / "docs/public-api.txt").write_bytes(profiles.ledger_bytes(lines))
            ledger = root / f"{name}-{package}.txt"
            ledger.write_bytes(profiles.ledger_bytes(lines))
            drivers[package] = {"ledger": str(ledger), "rustdoc": str(raw)}
            inventories[package] = lines
        entries.append(
            {
                "name": name,
                "default_features": default,
                "features": [],
                "target": "aarch64-unknown-linux-gnu",
                "drivers": drivers,
            }
        )
    path = root / "captures.json"
    path.write_text(json.dumps({"profiles": entries}))
    return path, inventories


def save(root: Path, evidence: dict) -> None:
    path = root / profiles.EVIDENCE
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(evidence, indent=2, sort_keys=True) + "\n")


def test_compact_profiles_reconstruct_physical_ledgers_and_real_item_definitions(
    tmp_path: Path,
) -> None:
    path, inventories = captures(tmp_path)
    evidence = profiles.record(tmp_path, path, inventories)
    save(tmp_path, evidence)
    loaded, issues = profiles.load(tmp_path, inventories)
    assert not issues
    assert loaded == evidence
    for profile in profiles.expanded(evidence, inventories):
        assert profile["target"] == "linux"
        for package, values in profile["drivers"].items():
            namespace = package.replace("-", "_")
            assert values["declarations"] == inventories[package]
            assert values["associated_types"] == [
                f"impl Iterator for {namespace}::Server ::type Item = u8"
            ]


def test_presence_and_exception_tampering_cannot_reconstruct_another_profile() -> None:
    encoded = profiles.encode(["a", "c"], ["a", "b"])
    assert profiles.decode(encoded, ["a", "b"]) == ["a", "c"]
    encoded["present"] = "2"
    with pytest.raises(ValueError, match="reconstruction hash"):
        profiles.decode(encoded, ["a", "b"])
    encoded["present"] = "4"
    with pytest.raises(ValueError, match="exceeds its baseline"):
        profiles.decode(encoded, ["a", "b"])


def test_ledger_and_rustdoc_must_be_the_same_physical_capture(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    (tmp_path / "default-libtmux-blocking.txt").write_text("struct libtmux_blocking::Other\n")
    with pytest.raises(ValueError, match="physical rustdoc capture"):
        profiles.record(tmp_path, path, inventories)


def test_missing_or_mislabelled_profiles_cannot_claim_feature_coverage(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    data = json.loads(path.read_text())
    data["profiles"].pop()
    path.write_text(json.dumps(data))
    with pytest.raises(ValueError, match="missing compiled feature profiles: all"):
        profiles.record(tmp_path, path, inventories)
    data["profiles"].append({**data["profiles"][0], "name": "all", "features": ["query"]})
    path.write_text(json.dumps(data))
    with pytest.raises(ValueError, match="required Cargo feature flags"):
        profiles.record(tmp_path, path, inventories)


def test_changed_compilation_inputs_invalidate_the_compact_proof(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    save(tmp_path, profiles.record(tmp_path, path, inventories))
    (tmp_path / "crates/libtmux-blocking/src/lib.rs").write_text("pub struct Other;\n")
    with pytest.raises(ValueError, match="source inputs changed"):
        profiles.load(tmp_path, inventories)


def test_item_changes_are_detected_even_when_the_public_ledger_is_unchanged(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    original = profiles.record(tmp_path, path, inventories)
    for profile in ("no-default", "default", "all"):
        raw = tmp_path / f"{profile}-libtmux-blocking.json"
        data = json.loads(raw.read_text())
        data["index"]["3"]["inner"]["assoc_type"]["type"] = {"primitive": "u16"}
        raw.write_text(json.dumps(data))
    changed = profiles.record(tmp_path, path, inventories)
    assert (
        original["baselines"]["libtmux-blocking"]["sha256"]
        == changed["baselines"]["libtmux-blocking"]["sha256"]
    )
    assert (
        original["baselines"]["libtmux-blocking"]["associated_types"]
        != changed["baselines"]["libtmux-blocking"]["associated_types"]
    )


def test_an_iterator_without_item_evidence_fails_closed(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    evidence = profiles.record(tmp_path, path, inventories)
    evidence["baselines"]["libtmux-blocking"]["associated_types"] = []
    for profile in evidence["profiles"]:
        profile["drivers"]["libtmux-blocking"]["associated_types"] = profiles.encode([], [])
    save(tmp_path, evidence)
    with pytest.raises(ValueError, match="no captured Item type"):
        profiles.load(tmp_path, inventories)


def test_argument_labels_do_not_erase_input_types_or_bounds() -> None:
    left = "fn<T: Clone>(&self, request: impl Fn(T) -> T, data: &[u8]) -> T"
    right = "fn<T: Clone>(&self, options: impl Fn(T) -> T, bytes: &[u8]) -> T"
    assert api.parameter_names(left) == api.parameter_names(right)
    assert api.parameter_names(left) != api.parameter_names(right.replace("Clone", "Copy"))
    assert api.parameter_names(left) != api.parameter_names(right.replace("&[u8]", "&[u16]"))
    assert api.parameter_names("fn(self: Box<Self>)") != api.parameter_names("fn(value: Box<Self>)")


def test_check_profiles_is_read_only_and_rejects_changed_associated_types(tmp_path: Path) -> None:
    path, _ = captures(tmp_path)
    assert api.main(["--root", str(tmp_path), "--record-profiles", str(path)]) == 0
    tracked = tmp_path / profiles.EVIDENCE
    original = tracked.read_bytes()
    assert api.main(["--root", str(tmp_path), "--check-profiles", str(path)]) == 0
    raw = tmp_path / "all-libtmux-blocking.json"
    data = json.loads(raw.read_text())
    data["index"]["3"]["inner"]["assoc_type"]["type"] = {"primitive": "u16"}
    raw.write_text(json.dumps(data))
    assert api.main(["--root", str(tmp_path), "--check-profiles", str(path)]) == 1
    assert tracked.read_bytes() == original


def test_equal_ledgers_do_not_hide_a_different_associated_item(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    for name in ("no-default", "default", "all"):
        raw = tmp_path / f"{name}-libtmux-blocking.json"
        data = json.loads(raw.read_text())
        data["index"]["3"]["inner"]["assoc_type"]["type"] = {"primitive": "u16"}
        raw.write_text(json.dumps(data))
    evidence = profiles.record(tmp_path, path, inventories)
    comparisons = api.profile_gaps(evidence, inventories, {})
    assert all(not row["uncovered"] for row in comparisons)
    assert all(len(row["associated_type_differences"]) == 1 for row in comparisons)


def test_an_all_feature_adapter_does_not_waive_a_missing_profile_counterpart(
    tmp_path: Path,
) -> None:
    path, inventories = captures(tmp_path)
    evidence = profiles.record(tmp_path, path, inventories)
    left = "impl Iterator for libtmux_blocking::Server"
    right = "impl Iterator for libtmux_tokio::Server"
    for entry in evidence["profiles"]:
        if entry["name"] == "default":
            proof = entry["drivers"]["libtmux-blocking"]
            proof["declarations"] = profiles.encode(
                ["struct libtmux_blocking::Server"], inventories["libtmux-blocking"]
            )
            proof["associated_types"] = profiles.encode(
                [], evidence["baselines"]["libtmux-blocking"]["associated_types"]
            )
    comparisons = api.profile_gaps(
        evidence, inventories, {right: {"kind": "closure-adapter", "_blocking": [left]}}
    )
    missing = next(row for row in comparisons if row["profile"] == "default")
    assert missing["uncovered"] == [
        {"tokio": right, "blocking": None, "status": "missing-blocking"}
    ]


def test_stream_iterator_mapping_requires_identical_compiled_item_types(tmp_path: Path) -> None:
    path, inventories = captures(tmp_path)
    extractor = profiles.renderer(tmp_path)
    for name in ("no-default", "default", "all"):
        raw = tmp_path / f"{name}-libtmux-tokio.json"
        data = json.loads(raw.read_text())
        data["index"]["2"]["inner"]["impl"]["trait"]["path"] = "Stream"
        data["paths"]["9"]["path"][-1] = "Stream"
        raw.write_text(json.dumps(data))
        lines = extractor.surface(str(raw))
        (tmp_path / f"{name}-libtmux-tokio.txt").write_bytes(profiles.ledger_bytes(lines))
        inventories["libtmux-tokio"] = lines
    evidence = profiles.record(tmp_path, path, inventories)
    policy = tmp_path / api.MAPPINGS
    policy.parent.mkdir(parents=True)
    policy.write_text(
        json.dumps(
            {
                "schema_version": 1,
                "mappings": [
                    {
                        "id": "iteration-server",
                        "kind": "iteration-adapter",
                        "reason": "Concrete, paired receiver with compiled Item evidence.",
                        "blocking": ["impl Iterator for libtmux_blocking::Server"],
                        "tokio": ["impl Stream for libtmux_tokio::Server"],
                        "evidence": [],
                    }
                ],
            }
        )
    )
    checked, _ = api.checked_mappings(tmp_path, inventories, evidence)
    assert checked["impl Stream for libtmux_tokio::Server"]["status"] == "verified-adapter"
    evidence["baselines"]["libtmux-blocking"]["associated_types"][0] = (
        "impl Iterator for libtmux_blocking::Server ::type Item = u16"
    )
    with pytest.raises(ValueError, match="changes the compiled Item payload"):
        api.checked_mappings(tmp_path, inventories, evidence)
    with pytest.raises(ValueError, match="requires compiled associated Item evidence"):
        api.checked_mappings(tmp_path, inventories)


def test_output_type_does_not_confuse_a_callback_or_function_pointer_return() -> None:
    declaration = "function libtmux_tokio::Server::scoped: async fn<T>(&self, body: impl AsyncFnOnce() -> T) -> Result<T, Error>"
    assert api.output_type(declaration) == "Result<T, Error>"
    pointer = "function libtmux_tokio::Server::factory: fn() -> fn(u8) -> u32"
    assert api.output_type(pointer) == "fn(u8) -> u32"
