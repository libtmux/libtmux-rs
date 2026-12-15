"""Negative controls for the source-owned complete-program manifests."""

import json
from pathlib import Path

import check_api_examples as CHECK
import pytest

CHECKOUT = Path(__file__).resolve().parents[3]


def write(root: Path, file: str, code: str) -> None:
    destination = root / file
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_text(code)


def example(name: str, targets: list[str]) -> dict:
    return {
        "id": f"rust-{name}",
        "title": name.title(),
        "description": f"A complete {name} example.",
        "sourceFile": f"crates/libtmux/examples/api_{name}.rs",
        "cargoExample": f"api_{name}",
        "targets": targets,
        "expectedOutput": name,
    }


def make_manifest(root: Path, directory: str, examples: list[dict]) -> dict:
    manifest = {
        "schemaVersion": 1,
        "language": "rust",
        "nativeInventory": CHECK.INVENTORY,
        "setupFiles": [
            {
                "sourceFile": f"crates/libtmux/examples/{directory}/consumer.toml",
                "name": "Cargo.toml",
            },
            {"sourceFile": "rust-toolchain.toml", "name": "rust-toolchain.toml"},
        ],
        "programFileName": "src/main.rs",
        "runCommand": "cargo run --quiet",
        "examples": examples,
    }
    write(root, manifest["setupFiles"][0]["sourceFile"], '[package]\nname = "example"\n')
    write(root, "rust-toolchain.toml", '[toolchain]\nchannel = "stable"\n')
    for item in examples:
        write(root, item["sourceFile"], "#[tokio::main]\nasync fn main() {}\n")
    write(root, f"crates/libtmux/examples/{directory}/manifest.json", json.dumps(manifest) + "\n")
    return manifest


@pytest.fixture
def root(tmp_path):
    """One checkout with both manifests, complete sources and the two inventories."""
    declarations = {
        "libtmux-core": "function libtmux_core::CreatedSession::pane: fn()\n",
        "libtmux": (
            "function libtmux::blocking::Server::new_session: fn()\n"
            "struct libtmux::tokio::Server\n"
            "function libtmux::tokio::Server::capture: fn()\n"
            "function libtmux::tokio::Server::sessions: fn()\n"
        ),
    }
    for package, code in declarations.items():
        write(tmp_path, f"crates/{package}/docs/public-api.txt", code)
    make_manifest(
        tmp_path,
        CHECK.TOKIO,
        [
            example("construction", ["libtmux::tokio::Server"]),
            example("listings", ["libtmux::tokio::Server::sessions"]),
        ],
    )
    mixed = example(
        "mixed",
        [
            "libtmux::blocking::Server::new_session",
            "libtmux_core::CreatedSession::pane",
            "libtmux::tokio::Server::capture",
        ],
    )
    make_manifest(tmp_path, CHECK.MIXED, [mixed])
    write(tmp_path, CHECK.MIXED_RECIPE, (CHECKOUT / CHECK.MIXED_RECIPE).read_text())
    write(tmp_path, mixed["sourceFile"], "fn main() {}\n")
    return tmp_path


@pytest.fixture
def tokio_manifest(root):
    return json.loads((root / f"crates/libtmux/examples/{CHECK.TOKIO}/manifest.json").read_text())


def tokio_path(root: Path) -> Path:
    return root / f"crates/libtmux/examples/{CHECK.TOKIO}/manifest.json"


def test_records_whole_files_and_native_targets(root, tokio_manifest):
    result = CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)
    assert len(result["examples"]) == 2
    assert sum(len(item["targets"]) for item in result["examples"]) == 2
    for example in result["examples"]:
        assert [item["name"] for item in example["files"]] == [
            "Cargo.toml",
            "rust-toolchain.toml",
            "src/main.rs",
        ]
        for item in example["files"]:
            assert item["code"] == (root / item["sourceFile"]).read_text()


def test_rejects_unknown_native_target(root, tokio_manifest):
    tokio_manifest["examples"][0]["targets"][0] = "libtmux::tokio::Server::invented"
    with pytest.raises(ValueError, match="unknown native target"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_a_target_in_the_other_driver_module_that_the_inventory_lacks(root, tokio_manifest):
    tokio_manifest["examples"][0]["targets"][0] = "libtmux::blocking::Server"
    with pytest.raises(ValueError, match="unknown native target"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_duplicate_native_target(root, tokio_manifest):
    target = tokio_manifest["examples"][0]["targets"][0]
    tokio_manifest["examples"][1]["targets"].append(target)
    with pytest.raises(ValueError, match="duplicate native target"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_unmapped_program(root):
    manifest = json.loads(tokio_path(root).read_text())
    manifest["examples"].pop()
    tokio_path(root).write_text(json.dumps(manifest) + "\n")
    with pytest.raises(ValueError, match="program files disagree"):
        CHECK.validate_workspace(root)


def test_rejects_missing_setup(root, tokio_manifest):
    tokio_manifest["setupFiles"].pop()
    with pytest.raises(ValueError, match="both Cargo and toolchain"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_the_other_manifests_consumer(root, tokio_manifest):
    other = f"crates/libtmux/examples/{CHECK.MIXED}/consumer.toml"
    tokio_manifest["setupFiles"][0]["sourceFile"] = other
    with pytest.raises(ValueError, match="the Cargo setup file must be"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_the_retired_package_inventory(root, tokio_manifest):
    tokio_manifest["nativeInventory"] = "crates/libtmux-tokio/docs/public-api.txt"
    with pytest.raises(ValueError, match="unexpected Rust example setup"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_source_outside_checkout(root, tokio_manifest):
    tokio_manifest["setupFiles"][0]["sourceFile"] = "../Cargo.toml"
    with pytest.raises(ValueError, match="source path leaves checkout"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_truncated_file(root, tokio_manifest):
    file = root / tokio_manifest["examples"][0]["sourceFile"]
    file.write_bytes(file.read_bytes().rstrip(b"\n"))
    with pytest.raises(ValueError, match="LF-terminated"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_hidden_helper(root, tokio_manifest):
    file = root / tokio_manifest["examples"][0]["sourceFile"]
    file.write_text(file.read_text() + "mod helper;\n")
    with pytest.raises(ValueError, match="hidden source helper"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


@pytest.mark.parametrize("root_name", ["libtmux-rs-dev", "libtmux-rs-test"])
def test_rejects_a_repository_socket_root(root, tokio_manifest, root_name):
    file = root / tokio_manifest["examples"][0]["sourceFile"]
    file.write_text(file.read_text() + f'const ROOT: &str = "/tmp/{root_name}/";\n')
    with pytest.raises(ValueError, match="repository socket root"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_rejects_missing_entrypoint(root, tokio_manifest):
    file = root / tokio_manifest["examples"][0]["sourceFile"]
    file.write_text(file.read_text().replace("async fn main()", "async fn helper()"))
    with pytest.raises(ValueError, match="displayed entrypoint"):
        CHECK.validate(root, tokio_manifest, directory=CHECK.TOKIO)


def test_workspace_reads_both_manifests_and_the_defining_crate_inventories(root):
    result = CHECK.validate_workspace(root)
    assert [item["id"] for item in result["examples"]] == [
        "rust-construction",
        "rust-listings",
        "rust-mixed",
    ]
    assert len(result["nativeInventories"]) == 2
    assert result["examples"][-1]["files"][-1]["code"] == "fn main() {}\n"


def test_checked_in_mixed_recipe_and_programs_pass():
    result = CHECK.validate_workspace(CHECKOUT)
    mixed = next(item for item in result["examples"] if item["id"] == "rust-mixed")
    assert (
        mixed["files"][-1]["code"]
        == (CHECKOUT / "crates/libtmux/examples/api_mixed.rs").read_text()
    )


@pytest.mark.parametrize(
    "command", ["cargo run --quiet -p libtmux", 'cargo run --quiet -- "$socket"', "cargo run\ntrue"]
)
def test_mixed_program_rejects_a_changed_run(command):
    manifest = json.loads((CHECKOUT / CHECK.MANIFEST).read_text())
    manifest["runCommand"] = command
    with pytest.raises(ValueError, match="unexpected Rust example setup"):
        CHECK.validate(CHECKOUT, manifest, directory=CHECK.MIXED)


@pytest.mark.parametrize("damage", ["missing", "duplicate", "invocation"])
def test_checked_in_guide_requires_one_recognised_mixed_recipe(tmp_path, damage):
    guide = (CHECKOUT / CHECK.MIXED_RECIPE).read_text()
    if damage == "missing":
        guide = guide.replace("```console\n", "```text\n")
    elif damage == "duplicate":
        guide += guide
    else:
        guide = guide.replace("--features tokio", "--features test-support")
    write(tmp_path, CHECK.MIXED_RECIPE, guide)
    with pytest.raises(ValueError, match="one mixed-reader command"):
        CHECK.expected_run_command(tmp_path, directory=CHECK.MIXED)


def test_tokio_recipe_keeps_its_default_run(root, tokio_manifest):
    tokio_manifest["runCommand"] = "tmux new-session -d && cargo run --quiet"
    tokio_path(root).write_text(json.dumps(tokio_manifest) + "\n")
    with pytest.raises(ValueError, match="unexpected Rust example setup"):
        CHECK.validate_workspace(root)


def test_a_missing_manifest_is_refused(root):
    tokio_path(root).unlink()
    with pytest.raises(ValueError, match="missing API example manifest"):
        CHECK.validate_workspace(root)


def test_missing_defining_crate_inventory_is_refused(root):
    (root / "crates/libtmux-core/docs/public-api.txt").unlink()
    with pytest.raises(ValueError, match="missing native public inventory"):
        CHECK.validate_workspace(root)


def test_native_target_from_another_crate_requires_its_own_inventory(root):
    write(root, "crates/libtmux-core/docs/public-api.txt", "struct libtmux_core::Other\n")
    with pytest.raises(ValueError, match="unknown native target: libtmux_core::CreatedSession"):
        CHECK.validate_workspace(root)


def test_duplicate_targets_across_manifests_are_refused(root):
    file = root / f"crates/libtmux/examples/{CHECK.MIXED}/manifest.json"
    manifest = json.loads(file.read_text())
    manifest["examples"][0]["targets"].append("libtmux::tokio::Server")
    file.write_text(json.dumps(manifest) + "\n")
    with pytest.raises(ValueError, match="duplicate native target"):
        CHECK.validate_workspace(root)


@pytest.mark.parametrize(
    ("path", "setup"),
    [
        ("README.md", "$ cargo run -- \"$(tmux display-message -p '#{socket_path}')\""),
        ("crates/libtmux/README.md", '$ cargo run -- "$socket"'),
        ("crates/libtmux/docs/new.md", "directory=$(mktemp -d)"),
        ("crates/tmux-mcp/docs/setup.md", "trap cleanup EXIT"),
        ("crates/libtmux/examples/api/README.md", "tmux -L demo new-session -d"),
        ("crates/tmux-workspace/README.md", "tmux kill-server"),
        ("crates/libtmux/src/tokio/new.rs", '$ TMUX_TMPDIR="$dir" cargo run'),
        ("crates/libtmux-core/src/lib.rs", 'while [ -S "$path" ]; do sleep 1; done'),
    ],
)
def test_rejects_example_shell_setup(root, path, setup):
    block = f"~~~console\n{setup}\n~~~\n"
    if path.endswith(".rs"):
        block = "".join(f"//! {line}\n" for line in block.splitlines())
    write(root, path, block)
    with pytest.raises(ValueError, match=path):
        CHECK.validate_workspace(root)


def test_rejects_a_tmux_launcher_in_a_shipped_example(root):
    path = "crates/libtmux/examples/private.rs"
    write(root, path, 'fn main() { std::process::Command::new("tmux").arg("new-session"); }\n')
    with pytest.raises(ValueError, match=path):
        CHECK.validate_workspace(root)


def test_accepts_shell_text_sent_to_a_pane(root):
    write(
        root,
        "README.md",
        '```rust\npane.send_line("tmux wait-for -S built")?;\n```\n'
        "```console\n$ cargo add libtmux\n$ cargo run\n```\n",
    )
    CHECK.validate_workspace(root)
