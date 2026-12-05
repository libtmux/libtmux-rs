from pathlib import Path

import check_example_width as check
import pytest

WIDE = "あ" * 41


def test_width_counts_display_columns_and_tabs() -> None:
    assert check.columns("あ\tx") == 5
    assert check.columns("x" * 80) == 80


def test_markdown_checks_commands_continuations_and_untagged_code() -> None:
    page = f"""```console
$ command \\
    more arguments
{WIDE}
```
~~~text
{WIDE}
~~~
```
# visible_shell_comment
```

    indented_example"""
    assert list(check.markdown_lines(page)) == [
        (2, "$ command \\"),
        (3, "    more arguments"),
        (10, "# visible_shell_comment"),
        (13, "    indented_example"),
    ]


def test_rustdoc_keeps_the_source_indent_and_skips_hidden_setup() -> None:
    source = f"""    /// Docs
    ///
    /// ```
    /// # {WIDE}
    /// let pane = 0;
    /// ```
    fn foo() {{}}

    #[doc = r#"
    ```no_run
    # {WIDE}
    println!("seen");
    ```
    "#]
"""
    assert list(check.rustdoc_lines(source)) == [
        (5, "    /// let pane = 0;"),
        (12, '    println!("seen");'),
    ]


def test_fences_inside_block_quotes_keep_source_positions() -> None:
    page = f"""> ~~~rust
> let quoted = "{WIDE}";
> ~~~

  > > ```console
  > > $ command {WIDE}
  > > {WIDE}
  > > ```

```text
> ```rust
> {WIDE}
```
"""
    assert list(check.markdown_lines(page)) == [
        (2, f'> let quoted = "{WIDE}";'),
        (6, f"  > > $ command {WIDE}"),
    ]


def test_a_fence_ends_at_the_block_quote_boundary() -> None:
    page = f"""> ```rust
> {WIDE}

Plain paragraph {WIDE}

```rust
> code can start with a Markdown quote marker
```
"""
    assert list(check.markdown_lines(page)) == [
        (2, f"> {WIDE}"),
        (7, "> code can start with a Markdown quote marker"),
    ]


@pytest.mark.parametrize(("start", "prefix"), [("/**", " * "), ("/*!", "")])
def test_block_rustdoc_checks_visible_code(start: str, prefix: str) -> None:
    source = f"""{start}
{prefix}```rust
{prefix}# hidden("{WIDE}");
{prefix}let visible = "{WIDE}";
{prefix}```
*/
"""
    assert list(check.rustdoc_lines(source)) == [(4, f'{prefix}let visible = "{WIDE}";')]


def test_block_rustdoc_ignores_markup_in_strings_and_ordinary_comments() -> None:
    source = f"""const NOTE: &str = r#"
/**
```rust
{WIDE}
```
*/
"#;
/* An ordinary block can contain a nested comment.
/**
```rust
{WIDE}
```
*/
*/
"""
    assert list(check.rustdoc_lines(source)) == []


def test_allow_matches_exact_source_and_cannot_go_stale(tmp_path: Path) -> None:
    relative = Path("README.md")
    path = tmp_path / relative
    path.write_text(f"```rust\n{WIDE}\n```\n")
    assert check.check_files(tmp_path, [relative], set(), set()) == [
        "README.md:2: 82 columns, limit 80",
    ]
    allow = {(relative, WIDE)}
    assert check.check_files(tmp_path, [relative], set(), allow) == []
    path.write_text("```rust\nshort();\n```\n")
    assert check.check_files(tmp_path, [relative], set(), allow) == [
        "README.md: unused width allowance",
    ]


@pytest.mark.parametrize("config", ["", "max_width = 100\nedition = '2024'\n", "max_width = 80\n"])
def test_formatter_copy_must_inherit_every_other_setting(tmp_path: Path, config: str) -> None:
    (tmp_path / "rustfmt.toml").write_text("max_width = 100\nedition = '2024'\n")
    examples = Path("crates/libtmux/examples")
    (tmp_path / examples).mkdir(parents=True)
    if config:
        (tmp_path / examples / "rustfmt.toml").write_text(config)
    assert check.formatter_problems(tmp_path, [examples / "demo.rs"])
    (tmp_path / examples / "rustfmt.toml").write_text("max_width = 80\nedition = '2024'\n")
    assert check.formatter_problems(tmp_path, [examples / "demo.rs"]) == []
