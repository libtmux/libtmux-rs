from __future__ import annotations

import json
from pathlib import Path

import api_parity as api
import profiles
import pytest
from inventory import CLIENTS, split

FLAGS = {
    "no-default": (False, ["blocking", "tokio"]),
    "default": (True, ["tokio"]),
    "all": (False, ["blocking", "tokio"]),
    "no-default/blocking-only": (False, ["blocking"]),
    "no-default/tokio-only": (False, ["tokio"]),
}
GENERICS = {"params": [], "where_predicates": []}


def document(clients: tuple[str, ...]) -> dict:
    """A `Server` in each enabled client module, each an `Iterator` of `u8`."""
    paths = {
        "0": {"path": ["libtmux"], "kind": "module"},
        "9": {"path": ["core", "iter", "Iterator"], "kind": "trait"},
    }
    index = {
        "0": {
            "id": 0,
            "name": "libtmux",
            "visibility": "public",
            "inner": {"module": {"items": []}},
        }
    }
    for client, base in (("blocking", 10), ("tokio", 20)):
        if client not in clients:
            continue
        index["0"]["inner"]["module"]["items"].append(base)
        paths[str(base)] = {"path": ["libtmux", client], "kind": "module"}
        paths[str(base + 1)] = {"path": ["libtmux", client, "Server"], "kind": "struct"}
        index[str(base)] = {
            "id": base,
            "name": client,
            "visibility": "public",
            "inner": {"module": {"items": [base + 1]}},
        }
        index[str(base + 1)] = {
            "id": base + 1,
            "name": "Server",
            "visibility": "public",
            "inner": {"struct": {"kind": "unit", "generics": GENERICS}},
        }
        index[str(base + 2)] = {
            "id": base + 2,
            "visibility": "default",
            "inner": {
                "impl": {
                    "trait": {"path": "Iterator", "id": 9},
                    "for": {"resolved_path": {"path": "Server", "id": base + 1}},
                    "generics": GENERICS,
                    "items": [base + 3],
                    "is_synthetic": False,
                    "blanket_impl": None,
                }
            },
        }
        index[str(base + 3)] = {
            "id": base + 3,
            "name": "Item",
            "visibility": "default",
            "inner": {
                "assoc_type": {"generics": GENERICS, "bounds": [], "type": {"primitive": "u8"}}
            },
        }
    if "blocking" in clients:
        index["0"]["inner"]["module"]["items"].append(30)
        index["30"] = {
            "id": 30,
            "visibility": "public",
            "inner": {"use": {"name": "Server", "id": 11, "is_glob": False}},
        }
    return {
        "root": 0,
        "target": {"triple": "aarch64-unknown-linux-gnu"},
        "paths": paths,
        "index": index,
    }


def captures(root: Path) -> tuple[Path, list[str]]:
    (root / "Cargo.toml").write_text("[workspace]\n")
    extractor = profiles.renderer(root)
    directory = root / "crates/libtmux"
    (directory / "src").mkdir(parents=True, exist_ok=True)
    (directory / "src/lib.rs").write_text("pub struct Server;\n")
    (directory / "Cargo.toml").write_text(
        '[package]\nname = "libtmux"\n[features]\ndefault = ["blocking"]\nblocking = []\ntokio = []\n'
    )
    entries = []
    for name, (default, features) in FLAGS.items():
        raw = root / f"{name}-libtmux.json"
        raw.parent.mkdir(exist_ok=True)
        clients = tuple(client for client in CLIENTS if client in features or default)
        raw.write_text(json.dumps(document(clients)))
        lines = extractor.surface(str(raw))
        ledger = root / f"{name}-libtmux.txt"
        ledger.write_bytes(profiles.ledger_bytes(lines))
        entries.append(
            {
                "name": name,
                "default_features": default,
                "features": features,
                "target": "aarch64-unknown-linux-gnu",
                "ledger": str(ledger),
                "rustdoc": str(raw),
            }
        )
    (directory / "docs").mkdir(exist_ok=True)
    lines = extractor.surface(str(root / "all-libtmux.json"))
    (directory / "docs/public-api.txt").write_bytes(profiles.ledger_bytes(lines))
    path = root / "captures.json"
    path.write_text(json.dumps({"profiles": entries}))
    return path, lines


def change_item(root: Path, client: str, definition: dict) -> None:
    """Give every profile's `client` Server a different `Iterator::Item`, leaving its ledger alone."""
    base = {"blocking": 10, "tokio": 20}[client]
    for name in FLAGS:
        if "/" in name and client not in FLAGS[name][1]:
            continue
        raw = root / f"{name}-libtmux.json"
        data = json.loads(raw.read_text())
        data["index"][str(base + 3)]["inner"]["assoc_type"]["type"] = definition
        raw.write_text(json.dumps(data))


def save(root: Path, evidence: dict) -> None:
    path = root / profiles.EVIDENCE
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(evidence, indent=2, sort_keys=True) + "\n")


def test_compact_profiles_reconstruct_physical_ledgers_and_real_item_definitions(
    tmp_path: Path,
) -> None:
    path, inventory = captures(tmp_path)
    clients = split(inventory)
    evidence = profiles.record(tmp_path, path, inventory)
    save(tmp_path, evidence)
    loaded, issues = profiles.load(tmp_path, clients)
    assert not issues
    assert loaded == evidence
    for profile in profiles.expanded(evidence, clients):
        assert profile["target"] == "linux"
        for client, values in profile["clients"].items():
            assert values["declarations"] == clients[client]
            assert values["associated_types"] == [
                f"impl Iterator for libtmux::{client}::Server ::type Item = u8"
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
    path, inventory = captures(tmp_path)
    (tmp_path / "default-libtmux.txt").write_text("struct libtmux::blocking::Other\n")
    with pytest.raises(ValueError, match="physical rustdoc capture"):
        profiles.record(tmp_path, path, inventory)


def test_missing_or_mislabelled_profiles_cannot_claim_feature_coverage(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    data = json.loads(path.read_text())
    data["profiles"] = [entry for entry in data["profiles"] if entry["name"] != "all"]
    path.write_text(json.dumps(data))
    with pytest.raises(ValueError, match="missing compiled feature profiles: all"):
        profiles.record(tmp_path, path, inventory)
    data["profiles"].append({**data["profiles"][0], "name": "all", "features": ["query"]})
    path.write_text(json.dumps(data))
    with pytest.raises(ValueError, match="required Cargo feature flags"):
        profiles.record(tmp_path, path, inventory)


def test_a_profile_without_both_clients_is_not_the_required_profile(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    data = json.loads(path.read_text())
    data["profiles"][0]["features"] = ["tokio"]
    path.write_text(json.dumps(data))
    with pytest.raises(ValueError, match="no-default does not use its required Cargo feature"):
        profiles.record(tmp_path, path, inventory)


def test_single_client_profiles_match_capabilities_even_when_presets_enable_clients(
    tmp_path: Path,
) -> None:
    captures(tmp_path)
    manifest = tmp_path / "crates/libtmux/Cargo.toml"
    manifest.write_text(
        '[features]\ndefault = ["blocking", "query", "plan"]\nblocking = []\ntokio = []\n'
        'query = []\nplan = []\nfull = ["blocking", "tokio", "query", "plan"]\n'
        'preset = ["full"]\n'
    )
    mixed = profiles.required_profiles(tmp_path)
    extra, pairs = profiles.single_client_profiles(tmp_path, mixed)
    assert set(pairs.values()) == {
        (name, client)
        for name in ("no-default", "query", "plan", "capabilities/default")
        for client in CLIENTS
    }
    for single, (name, client) in pairs.items():
        defaults, features = (mixed | extra)[name]
        assert not defaults
        assert extra[single] == (False, (features - set(CLIENTS)) | {client})
    assert extra["capabilities/default"] == (False, {"blocking", "tokio", "query", "plan"})


def test_missing_single_client_capture_fails_the_profile_check(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    data = json.loads(path.read_text())
    data["profiles"].pop()
    path.write_text(json.dumps(data))
    with pytest.raises(
        ValueError, match="missing compiled feature profiles: no-default/tokio-only"
    ):
        profiles.record(tmp_path, path, inventory)


@pytest.mark.parametrize("client", CLIENTS)
def test_root_server_export_is_checked_in_each_single_client_profile(
    tmp_path: Path, client: str
) -> None:
    path, inventory = captures(tmp_path)
    raw = tmp_path / f"no-default/{client}-only-libtmux.json"
    doc = json.loads(raw.read_bytes())
    if client == "blocking":
        doc["index"]["0"]["inner"]["module"]["items"].remove(30)
        del doc["index"]["30"]
    else:
        doc["index"]["0"]["inner"]["module"]["items"].append(30)
        doc["index"]["30"] = document(CLIENTS)["index"]["30"]
        doc["index"]["30"]["inner"]["use"]["id"] = 21
    raw.write_text(json.dumps(doc))
    lines = profiles.renderer(tmp_path).surface(str(raw))
    raw.with_suffix(".txt").write_bytes(profiles.ledger_bytes(lines))
    expectation = "export" if client == "blocking" else "omit"
    with pytest.raises(ValueError, match=rf"{client}-only must {expectation} libtmux::Server"):
        profiles.record(tmp_path, path, inventory)


def test_changed_compilation_inputs_invalidate_the_compact_proof(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    save(tmp_path, profiles.record(tmp_path, path, inventory))
    (tmp_path / "crates/libtmux/src/lib.rs").write_text("pub struct Other;\n")
    with pytest.raises(ValueError, match="source inputs changed"):
        profiles.load(tmp_path, split(inventory))


def test_item_changes_are_detected_even_when_the_public_ledger_is_unchanged(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    original = profiles.record(tmp_path, path, inventory)
    change_item(tmp_path, "blocking", {"primitive": "u16"})
    changed = profiles.record(tmp_path, path, inventory)
    assert original["baselines"]["blocking"]["sha256"] == changed["baselines"]["blocking"]["sha256"]
    assert (
        original["baselines"]["blocking"]["associated_types"]
        != changed["baselines"]["blocking"]["associated_types"]
    )
    assert original["baselines"]["tokio"] == changed["baselines"]["tokio"]


def test_an_iterator_without_item_evidence_fails_closed(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    evidence = profiles.record(tmp_path, path, inventory)
    evidence["baselines"]["blocking"]["associated_types"] = []
    for profile in evidence["profiles"]:
        profile["clients"]["blocking"]["associated_types"] = profiles.encode([], [])
    save(tmp_path, evidence)
    with pytest.raises(ValueError, match="no captured Item type"):
        profiles.load(tmp_path, split(inventory))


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
    raw = tmp_path / "all-libtmux.json"
    data = json.loads(raw.read_text())
    data["index"]["13"]["inner"]["assoc_type"]["type"] = {"primitive": "u16"}
    raw.write_text(json.dumps(data))
    assert api.main(["--root", str(tmp_path), "--check-profiles", str(path)]) == 1
    assert tracked.read_bytes() == original


def test_equal_ledgers_do_not_hide_a_different_associated_item(tmp_path: Path) -> None:
    path, inventory = captures(tmp_path)
    change_item(tmp_path, "blocking", {"primitive": "u16"})
    evidence = profiles.record(tmp_path, path, inventory)
    comparisons = api.profile_gaps(evidence, split(inventory), {})
    assert all(not row["uncovered"] for row in comparisons)
    assert all(len(row["associated_type_differences"]) == 1 for row in comparisons)


def test_an_all_feature_adapter_does_not_waive_a_missing_profile_counterpart(
    tmp_path: Path,
) -> None:
    path, inventory = captures(tmp_path)
    clients = split(inventory)
    evidence = profiles.record(tmp_path, path, inventory)
    left = "impl Iterator for libtmux::blocking::Server"
    right = "impl Iterator for libtmux::tokio::Server"
    for entry in evidence["profiles"]:
        if entry["name"] == "default":
            proof = entry["clients"]["blocking"]
            proof["declarations"] = profiles.encode(
                ["struct libtmux::blocking::Server"], clients["blocking"]
            )
            proof["associated_types"] = profiles.encode(
                [], evidence["baselines"]["blocking"]["associated_types"]
            )
    comparisons = api.profile_gaps(
        evidence, clients, {right: {"kind": "closure-adapter", "_blocking": [left]}}
    )
    missing = next(row for row in comparisons if row["profile"] == "default")
    assert missing["uncovered"] == [
        {"tokio": right, "blocking": None, "status": "missing-blocking"}
    ]


def test_stream_iterator_mapping_requires_identical_compiled_item_types(tmp_path: Path) -> None:
    path, _ = captures(tmp_path)
    extractor = profiles.renderer(tmp_path)
    for name in FLAGS:
        raw = tmp_path / f"{name}-libtmux.json"
        data = json.loads(raw.read_text())
        if "22" not in data["index"]:
            continue
        data["index"]["22"]["inner"]["impl"]["trait"]["path"] = "Stream"
        raw.write_text(json.dumps(data))
        lines = extractor.surface(str(raw))
        raw.with_suffix(".txt").write_bytes(profiles.ledger_bytes(lines))
    inventory = extractor.surface(str(tmp_path / "all-libtmux.json"))
    assert "impl Stream for libtmux::tokio::Server" in inventory
    (tmp_path / "crates/libtmux/docs/public-api.txt").write_bytes(profiles.ledger_bytes(inventory))
    evidence = profiles.record(tmp_path, path, inventory)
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
                        "blocking": ["impl Iterator for libtmux::blocking::Server"],
                        "tokio": ["impl Stream for libtmux::tokio::Server"],
                        "evidence": [],
                    }
                ],
            }
        )
    )
    inventories = {"libtmux-core": [], "libtmux": inventory}
    names = api.Names(inventory)
    checked, _ = api.checked_mappings(tmp_path, inventories, names, evidence)
    assert checked["impl Stream for libtmux::tokio::Server"]["status"] == "verified-adapter"
    evidence["baselines"]["blocking"]["associated_types"][0] = (
        "impl Iterator for libtmux::blocking::Server ::type Item = u16"
    )
    with pytest.raises(ValueError, match="changes the compiled Item payload"):
        api.checked_mappings(tmp_path, inventories, names, evidence)
    with pytest.raises(ValueError, match="requires compiled associated Item evidence"):
        api.checked_mappings(tmp_path, inventories, names)


def test_output_type_does_not_confuse_a_callback_or_function_pointer_return() -> None:
    declaration = "function libtmux::tokio::Server::scoped: async fn<T>(&self, body: impl AsyncFnOnce() -> T) -> Result<T, Error>"
    assert api.output_type(declaration) == "Result<T, Error>"
    pointer = "function libtmux::tokio::Server::factory: fn() -> fn(u8) -> u32"
    assert api.output_type(pointer) == "fn(u8) -> u32"
