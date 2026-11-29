"""Ordinary examples must work through the public client without fixture helpers."""

from pathlib import Path

import check_doctests_run as CHECK
import pytest


def write(root: Path, name: str, code: str) -> Path:
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(code)
    return path


def violations(root: Path) -> list[str]:
    return CHECK.fixture_violations(root)


@pytest.mark.parametrize(
    "code",
    [
        "# use libtmux_tokio::test::TestServer;\nlet server = TestServer::new().await?;",
        "use libtmux::{blocking::{test::{TestServer as Fixture}}};\nFixture::new()?;",
        "use libtmux_tokio as client;\nuse client::test::retry_until;",
        "extern crate libtmux_blocking as client;\nclient::test::unique_name();",
        '# #[cfg(feature = "test-support")]\nassert!(true);',
    ],
)
def test_hidden_setup_and_aliased_fixture_paths_are_reported(tmp_path: Path, code: str) -> None:
    write(
        tmp_path,
        "crates/client/src/lib.rs",
        "/// ```no_run\n"
        + "".join(f"/// {line}\n" for line in code.splitlines())
        + "/// ```\npub struct Client;\n",
    )
    assert any("fixture" in error for error in violations(tmp_path))


def test_comments_and_string_data_are_not_fixture_imports(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "crates/client/examples/ordinary.rs",
        r"""// use libtmux_tokio::test::TestServer;
/* use libtmux::test::TestServer; */
const TEXT: &str = r###"use libtmux_blocking::test::TestServer;"###;
fn main() { assert!(!TEXT.is_empty()); }
""",
    )
    assert violations(tmp_path) == []


def test_doc_attributes_follow_included_rust_programs(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/src/lib.rs",
        '#[doc = concat!("```no_run\\n", include_str!("../docs/task.rs"), "\\n``` ")]\npub struct Client;\n',
    )
    write(tmp_path, "crates/client/docs/task.rs", "use libtmux_blocking::test::TestServer;\n")
    assert any("lib.rs" in error and "task.rs" in error for error in violations(tmp_path))


def test_cfg_without_test_support_is_allowed(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/examples/task.rs",
        '#![cfg(not(feature = "test-support"))]\nfn main() {}\n',
    )
    assert violations(tmp_path) == []


def test_cargo_target_cannot_require_fixture_support(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "crates/client/Cargo.toml",
        """[package]
name = "client"
[features]
test-support = []
[[example]]
name = "task"
required-features = ["test-support"]
""",
    )
    write(tmp_path, "crates/client/examples/task.rs", "fn main() {}\n")
    assert any("required-features" in error for error in violations(tmp_path))


def test_consumer_setup_cannot_enable_fixture_helpers(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/examples/api/consumer.toml",
        """[package]
name = "reader"
[dependencies]
libtmux = { version = "0.1.2", features = ["test-support"] }
""",
    )
    assert any("consumer.toml" in error for error in violations(tmp_path))


def test_development_feature_unification_does_not_change_the_reader_contract(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "crates/client/Cargo.toml",
        """[package]
name = "client"
[dev-dependencies]
libtmux = { version = "0.1.2", features = ["test-support"] }
""",
    )
    write(tmp_path, "crates/client/examples/task.rs", "fn main() {}\n")
    assert violations(tmp_path) == []


@pytest.mark.parametrize(
    "command",
    [
        "cargo run --example reader_fixture -- -- cargo run",
        "cargo run --features test-support --example task",
    ],
)
def test_readme_commands_cannot_redirect_an_ordinary_task_to_a_fixture(
    tmp_path: Path, command: str
) -> None:
    write(tmp_path, "crates/client/README.md", f"## Create a session\n\n```sh\n{command}\n```\n")
    assert any("fixture" in error for error in violations(tmp_path))


def test_readme_prose_and_quoted_shell_output_are_not_helper_imports(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/README.md",
        """Use TestServer when a fixture owns the daemon.

```sh
printf '%s\\n' 'cargo run --example reader_fixture'
```
""",
    )
    assert violations(tmp_path) == []


def test_fixture_subject_exemption_does_not_extend_to_the_next_task(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/libtmux-blocking/README.md",
        """## Isolate a native test

```rust
use libtmux_blocking::test::TestServer;
```

## Capture a pane

```rust
use libtmux_blocking::test::TestServer;
```
""",
    )
    found = violations(tmp_path)
    assert len(found) == 1
    assert "Capture a pane" in found[0]


def test_fixture_api_and_actual_cleanup_harness_are_exempt(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/libtmux-blocking/src/test.rs",
        "/// ```\n/// use libtmux_blocking::test::TestServer;\n/// ```\npub struct TestServer;\n",
    )
    write(
        tmp_path,
        "crates/libtmux-tokio/examples/sweep.rs",
        "fn main() { libtmux_tokio::test::reap_abandoned_servers(std::time::Duration::ZERO); }\n",
    )
    write(tmp_path, "crates/client/tests/fixture.rs", "use libtmux_tokio::test::TestServer;\n")
    assert violations(tmp_path) == []


def test_a_cargo_renamed_client_cannot_hide_fixture_imports(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/Cargo.toml",
        """[package]
name = "client"
[dev-dependencies]
tmux = { package = "libtmux-tokio", version = "0.1.2", features = ["test-support"] }
""",
    )
    write(tmp_path, "crates/client/examples/task.rs", "use tmux::test::TestServer;\nfn main() {}\n")
    assert any("task.rs" in error for error in violations(tmp_path))


def test_real_test_and_benchmark_commands_remain_harness_infrastructure(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/README.md",
        """```sh
cargo test --features test-support
cargo bench --features test-support,control-mode --bench waits
```
""",
    )
    assert violations(tmp_path) == []


def test_a_custom_cargo_example_path_is_an_ordinary_program(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/Cargo.toml",
        """[package]
name = "client"
[[example]]
name = "task"
path = "docs/task.rs"
""",
    )
    write(
        tmp_path,
        "crates/client/docs/task.rs",
        "use libtmux_tokio::test::TestServer;\nfn main() {}\n",
    )
    assert any("task.rs" in error for error in violations(tmp_path))


def test_a_forged_doc_include_in_a_comment_does_not_wire_a_readme(tmp_path: Path) -> None:
    page = write(tmp_path, "crates/client/README.md", "```rust\nassert!(true);\n```\n")
    write(
        tmp_path,
        "crates/client/src/lib.rs",
        '// #![doc = include_str!("../README.md")]\npub struct Client;\n',
    )
    assert CHECK.unwired_readmes(tmp_path) == [page]


def test_tokio_test_attribute_and_an_unrelated_test_module_are_allowed(tmp_path: Path) -> None:
    write(
        tmp_path,
        "crates/client/examples/task.rs",
        "#[tokio::test]\nasync fn works() {}\nfn main() { other::test(); }\n",
    )
    assert violations(tmp_path) == []
