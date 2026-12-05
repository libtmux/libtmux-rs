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


def test_unknown_policy_kind_cannot_waive_a_domain_operation(tmp_path: Path) -> None:
    declaration = "function libtmux_blocking::Pane::kill: fn(&self)"
    root = fixture(tmp_path, blocking=[declaration, "struct libtmux_blocking::Server"])
    policy(root, mapping("runtime-policy", [declaration], []))
    with pytest.raises(ValueError, match="unknown mapping kind"):
        api.build_report(root)


def test_duplicate_mapping_identifiers_are_rejected(tmp_path: Path) -> None:
    first = "function libtmux_blocking::Server::first: fn() -> u8"
    second = "function libtmux_blocking::Server::second: fn() -> u16"
    first_async = first.replace("libtmux_blocking", "libtmux_tokio").replace("fn()", "async fn()")
    second_async = second.replace("libtmux_blocking", "libtmux_tokio").replace("fn()", "async fn()")
    root = fixture(tmp_path, blocking=[first, second], tokio=[first_async, second_async])
    policy(
        root,
        mapping("closure-adapter", [first], [first_async]),
        mapping("closure-adapter", [second], [second_async]),
    )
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


def test_reader_adaptation_preserves_limits_and_error_types(tmp_path: Path) -> None:
    left = "function libtmux_blocking::Server::upload: fn(&self, source: impl std::io::Read, limit: usize) -> Result<(), libtmux_blocking::Error>"
    right = "function libtmux_tokio::Server::upload: async fn(&self, source: impl tokio::io::AsyncRead, limit: usize) -> Result<(), libtmux_tokio::Error>"
    root = fixture(
        tmp_path,
        blocking=[left, "struct libtmux_blocking::Server"],
        tokio=[right, "struct libtmux_tokio::Server"],
    )
    policy(root, mapping("reader-adapter", [left], [right]))
    assert api.build_report(root)["driver_status_counts"]["verified-adapter"] == 1
    different_limit = right.replace("limit: usize", "limit: u32")
    (root / "crates/libtmux-tokio/docs/public-api.txt").write_text(
        different_limit + "\nstruct libtmux_tokio::Server\n"
    )
    policy(root, mapping("reader-adapter", [left], [different_limit]))
    with pytest.raises(ValueError, match="changes input, output or error"):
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


def test_equal_alias_spelling_does_not_prove_shared_cargo_identity(tmp_path: Path) -> None:
    root = fixture(
        tmp_path,
        blocking=["struct libtmux_blocking::PaneId = libtmux_core::target::PaneId"],
        tokio=["struct libtmux_tokio::PaneId = libtmux_core::target::PaneId"],
    )
    (root / "Cargo.toml").write_text(
        '[workspace.dependencies]\nlibtmux-core = { path = "different-core" }\n'
    )
    with pytest.raises(ValueError, match="same workspace Cargo core identity"):
        api.build_report(root)


def test_native_additions_do_not_waive_or_create_a_tokio_obligation(tmp_path: Path) -> None:
    root = fixture(
        tmp_path,
        blocking=[
            "function libtmux_blocking::Server::native_policy: fn(&self)",
            "struct libtmux_blocking::Server",
        ],
    )
    report = api.build_report(root)
    assert report["tokio_to_native"] == {
        "source_records": 1,
        "covered_records": 1,
        "uncovered_records": 0,
        "all_features_percent": 100.0,
        "native_additions": 1,
    }
    assert report["parity_status"] == "declared-complete"


def test_report_status_and_missing_plan_claims_follow_the_actual_surface(tmp_path: Path) -> None:
    left = "function libtmux_blocking::Server::run_plan: fn(&self) -> u8"
    right = "function libtmux_tokio::Server::run_plan: async fn(&self) -> u8"
    root = fixture(
        tmp_path,
        blocking=[left, "struct libtmux_blocking::Server"],
        tokio=[right, "struct libtmux_tokio::Server"],
    )
    complete = api.markdown(api.build_report(root))
    assert "**DECLARED-COMPLETE**" in complete
    assert "run_plan is absent" not in complete
    assert "Uncovered native callable paths" not in complete
    (root / "crates/libtmux-blocking/docs/public-api.txt").write_text(
        "struct libtmux_blocking::Server\n"
    )
    incomplete = api.markdown(api.build_report(root))
    assert "**INCOMPLETE**" in incomplete
    assert "`run_plan`" in incomplete
