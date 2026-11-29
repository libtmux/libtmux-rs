from __future__ import annotations

import json
from pathlib import Path

import api_parity as api
import pytest


def fixture(
    root: Path,
    *,
    blocking: list[str] | None = None,
    tokio: list[str] | None = None,
    facade: list[str] | None = None,
) -> Path:
    inventories = {
        "libtmux-core": ["struct libtmux_core::PaneId"],
        "libtmux-blocking": blocking or ["struct libtmux_blocking::Server"],
        "libtmux-tokio": tokio or ["struct libtmux_tokio::Server"],
        "libtmux": facade or ["struct libtmux::PaneId = libtmux_core::target::PaneId"],
    }
    (root / "Cargo.toml").write_text(
        '[workspace.dependencies]\nlibtmux-core = { path = "crates/libtmux-core" }\n'
    )
    for package, lines in inventories.items():
        directory = root / "crates" / package
        (directory / "docs").mkdir(parents=True)
        (directory / "src").mkdir()
        (directory / "docs/public-api.txt").write_text("\n".join(sorted(lines)) + "\n")
        (directory / "Cargo.toml").write_text(
            f'[package]\nname = "{package}"\nversion = "0.0.0"\n'
            "[dependencies]\nlibtmux-core = { workspace = true }\n"
            "[features]\ndefault = []\n"
        )
    (root / api.MAPPINGS).parent.mkdir(parents=True)
    (root / api.MAPPINGS).write_text('{"schema_version": 1, "mappings": []}\n')
    return root


def policy(root: Path, *mappings: dict) -> None:
    (root / api.MAPPINGS).write_text(json.dumps({"schema_version": 1, "mappings": mappings}))


def mapping(kind: str, blocking: list[str], tokio: list[str], **extra: object) -> dict:
    return {
        "id": "verified-case",
        "kind": kind,
        "blocking": blocking,
        "tokio": tokio,
        "reason": "An individually checked fixture, with no namespace waiver.",
        "evidence": [],
        **extra,
    }


def test_exact_coverage_and_async_only_difference(tmp_path: Path) -> None:
    root = fixture(
        tmp_path,
        blocking=[
            "function libtmux_blocking::Server::version: fn(&self) -> u32",
            "struct libtmux_blocking::Server",
        ],
        tokio=[
            "function libtmux_tokio::Server::version: async fn(&self) -> u32",
            "struct libtmux_tokio::Server",
        ],
    )
    report = api.build_report(root)
    assert report["parity_status"] == "declared-complete"
    assert report["driver_status_counts"] == {"matching": 1, "runtime-async-only": 1}
    assert report["coverage"] == {
        "libtmux-core": 1,
        "libtmux-blocking": 2,
        "libtmux-tokio": 2,
        "libtmux": 1,
    }
    assert api.main(["--root", str(root), "--record"]) == 0
    assert api.main(["--root", str(root), "--require-parity"]) == 0


def test_inventory_current_never_implies_full_parity(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root = fixture(
        tmp_path,
        tokio=[
            "function libtmux_tokio::Pane::capture: async fn(&self) -> Vec<u8>",
            "struct libtmux_tokio::Server",
        ],
    )
    assert api.main(["--root", str(root), "--record"]) == 0
    assert api.main(["--root", str(root), "--check-inventory"]) == 0
    assert api.main(["--root", str(root), "--require-parity"]) == 1
    output = capsys.readouterr()
    assert "INCOMPLETE" in output.out
    assert "Full parity requirement FAILED" in output.err


def test_shape_and_error_differences_are_not_async_exceptions(tmp_path: Path) -> None:
    root = fixture(
        tmp_path,
        blocking=[
            "function libtmux_blocking::Pane::width: fn(&self) -> &u32",
            "struct libtmux_blocking::Server",
        ],
        tokio=[
            "function libtmux_tokio::Pane::width: fn(&self) -> u32",
            "struct libtmux_tokio::Server",
        ],
    )
    assert api.build_report(root)["driver_status_counts"]["declaration-difference"] == 1
    assert api.normalise("Result<u32, Error>", "libtmux-blocking", {}) != api.normalise(
        "Result<u32, libtmux_tokio::Error>", "libtmux-tokio", {}
    )


def test_common_core_export_is_a_positive_mapping_not_missing_type(tmp_path: Path) -> None:
    declaration = "struct libtmux_tokio::PaneId = libtmux_core::target::PaneId"
    facade = "struct libtmux::PaneId = libtmux_core::target::PaneId"
    root = fixture(tmp_path, tokio=[declaration, "struct libtmux_tokio::Server"])
    policy(
        root,
        mapping(
            "shared-core-export",
            [],
            [declaration],
            facade=facade,
            cargo_origin="libtmux_core::target::PaneId",
        ),
    )
    report = api.build_report(root)
    assert report["parity_status"] == "declared-complete"
    assert report["raw_driver_record_counts"]["missing-blocking"] == 1
    assert report["driver_status_counts"]["verified-shared-core"] == 1


def test_similarly_named_core_type_is_not_the_same_cargo_type(tmp_path: Path) -> None:
    declaration = "struct libtmux_tokio::PaneId = libtmux_core::target::PaneId"
    facade = "struct libtmux::PaneId = libtmux_core::target::WindowId"
    root = fixture(tmp_path, tokio=[declaration, "struct libtmux_tokio::Server"], facade=[facade])
    policy(
        root,
        mapping(
            "shared-core-export",
            [],
            [declaration],
            facade=facade,
            cargo_origin="libtmux_core::target::PaneId",
        ),
    )
    with pytest.raises(ValueError, match="Cargo type identity"):
        api.build_report(root)


def test_common_root_mapping_cannot_hide_a_conflicting_native_type(tmp_path: Path) -> None:
    left = "struct libtmux_blocking::PaneId = libtmux_core::target::WindowId"
    right = "struct libtmux_tokio::PaneId = libtmux_core::target::PaneId"
    root = fixture(tmp_path, blocking=[left], tokio=[right])
    policy(
        root,
        mapping(
            "shared-core-export",
            [],
            [right],
            facade="struct libtmux::PaneId = libtmux_core::target::PaneId",
            cargo_origin="libtmux_core::target::PaneId",
        ),
    )
    report = api.build_report(root)
    assert report["driver_status_counts"] == {"declaration-difference": 1}
    assert report["parity_status"] == "incomplete"


def test_shared_alias_needs_the_same_workspace_dependency(tmp_path: Path) -> None:
    declaration = "struct libtmux_tokio::PaneId = libtmux_core::target::PaneId"
    root = fixture(tmp_path, tokio=[declaration, "struct libtmux_tokio::Server"])
    (root / "Cargo.toml").write_text(
        '[workspace.dependencies]\nlibtmux-core = { path = "different-core" }\n'
    )
    policy(
        root,
        mapping(
            "shared-core-export",
            [],
            [declaration],
            facade="struct libtmux::PaneId = libtmux_core::target::PaneId",
            cargo_origin="libtmux_core::target::PaneId",
        ),
    )
    with pytest.raises(ValueError, match="same workspace Cargo"):
        api.build_report(root)


def test_runtime_policy_cannot_hide_a_missing_pane_operation(tmp_path: Path) -> None:
    declaration = "function libtmux_blocking::Pane::kill: fn(&self)"
    root = fixture(tmp_path, blocking=[declaration, "struct libtmux_blocking::Server"])
    policy(root, mapping("runtime-policy", [declaration], []))
    with pytest.raises(ValueError, match="cannot waive a domain"):
        api.build_report(root)


def test_iteration_trait_cannot_hide_a_missing_receiver(tmp_path: Path) -> None:
    declaration = "impl Stream for libtmux_tokio::control::PaneOutput"
    root = fixture(tmp_path, tokio=[declaration, "struct libtmux_tokio::control::PaneOutput"])
    policy(root, mapping("runtime-interface", [], [declaration]))
    with pytest.raises(ValueError, match="actual object in both clients"):
        api.build_report(root)


def test_notice_adapter_checks_receiver_and_shared_payload(tmp_path: Path) -> None:
    left = "impl Iterator for libtmux_blocking::control::ControlEvents"
    right = "function libtmux_tokio::control::ControlEvents::next_notice: async fn(&mut self) -> Option<Result<libtmux_tokio::control::ControlNotice, libtmux_tokio::Error>>"
    receive = "function libtmux_blocking::control::ControlEvents::next_event: fn(&mut self) -> Result<Option<libtmux_blocking::control::ControlNotice>, libtmux_blocking::control::ControlError>"
    root = fixture(
        tmp_path,
        blocking=[
            left,
            receive,
            "enum libtmux_blocking::control::ControlNotice = libtmux_core::control::ControlNotice",
        ],
        tokio=[
            right,
            "enum libtmux_tokio::control::ControlNotice = libtmux_core::control::ControlNotice",
        ],
    )
    (root / "crates/libtmux-blocking/src/control.rs").write_text(
        "type Item = Result<ControlNotice, ControlError>;\nself.next_event().transpose()\n"
    )
    policy(root, mapping("iterator-adapter", [left], [right]))
    assert api.build_report(root)["driver_status_counts"]["verified-adapter"] == 2
    changed = right.replace("::next_notice:", "::unrelated:")
    inventory = root / "crates/libtmux-tokio/docs/public-api.txt"
    inventory.write_text(inventory.read_text().replace(right, changed))
    policy(root, mapping("iterator-adapter", [left], [changed]))
    with pytest.raises(ValueError, match="no matching fallible notice"):
        api.build_report(root)


def test_duplicate_mapping_identifiers_are_rejected(tmp_path: Path) -> None:
    first = "struct libtmux_blocking::CancellationToken"
    second = "struct libtmux_blocking::RequestOptions"
    root = fixture(tmp_path, blocking=[first, second])
    policy(root, mapping("runtime-policy", [first], []), mapping("runtime-policy", [second], []))
    with pytest.raises(ValueError, match="duplicate parity mapping ID"):
        api.build_report(root)


def test_closure_adapter_checks_actual_callable_types(tmp_path: Path) -> None:
    left = "function libtmux_blocking::Server::with_value: fn<T>(&self, f: impl FnMut() -> T) -> T"
    right = "function libtmux_tokio::Server::with_value: async fn<T>(&self, f: impl AsyncFnMut() -> T) -> T"
    root = fixture(
        tmp_path,
        blocking=[left, "struct libtmux_blocking::Server"],
        tokio=[right, "struct libtmux_tokio::Server"],
    )
    policy(root, mapping("closure-adapter", [left], [right]))
    assert api.build_report(root)["driver_status_counts"]["verified-adapter"] == 1
    changed = right.removesuffix(" -> T") + " -> bool"
    (root / "crates/libtmux-tokio/docs/public-api.txt").write_text(
        changed + "\nstruct libtmux_tokio::Server\n"
    )
    policy(root, mapping("closure-adapter", [left], [changed]))
    with pytest.raises(ValueError, match="changes input, output or error"):
        api.build_report(root)


def test_missing_counterpart_does_not_become_a_closure_equivalent(tmp_path: Path) -> None:
    left = "function libtmux_blocking::Server::with_value: fn(&self)"
    root = fixture(tmp_path, blocking=[left, "struct libtmux_blocking::Server"])
    policy(root, mapping("closure-adapter", [left], []))
    with pytest.raises(ValueError, match="one actual callable"):
        api.build_report(root)


def test_inventory_mutation_is_detected_even_when_old_report_exists(tmp_path: Path) -> None:
    root = fixture(tmp_path)
    assert api.main(["--root", str(root), "--record"]) == 0
    inventory = root / "crates/libtmux-tokio/docs/public-api.txt"
    inventory.write_text("function libtmux_tokio::Pane::capture: fn()\n" + inventory.read_text())
    assert api.main(["--root", str(root), "--check-inventory"]) == 1


def test_feature_directive_changes_are_not_hidden_by_all_feature_union(tmp_path: Path) -> None:
    root = fixture(tmp_path)
    source = root / "crates/libtmux-tokio/src/lib.rs"
    source.write_text('#[cfg(feature = "query")]\npub struct Thing;\n')
    assert api.main(["--root", str(root), "--record"]) == 0
    assert api.main(["--root", str(root), "--check-inventory"]) == 0
    source.write_text('#[cfg(feature = "plan")]\npub struct Thing;\n')
    assert api.main(["--root", str(root), "--check-inventory"]) == 1


def test_unknown_and_duplicate_records_fail_closed(tmp_path: Path) -> None:
    root = fixture(tmp_path)
    path = root / "crates/libtmux-tokio/docs/public-api.txt"
    path.write_text("future_kind libtmux_tokio::unknown\n")
    with pytest.raises(ValueError, match="unknown public inventory"):
        api.build_report(root)
    path.write_text("struct libtmux_tokio::Server\nstruct libtmux_tokio::Server\n")
    with pytest.raises(ValueError, match="sorted and unique"):
        api.build_report(root)
