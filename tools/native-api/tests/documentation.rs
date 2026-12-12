//! Preserve data while adapting the shared examples to the blocking client.

use native_api::{native_documentation, transform};

#[test]
fn documentation_markers_inside_raw_data_do_not_change_the_program() {
    let source = r####"fn value() -> &'static str {
    r###"
/// ```rust
/// let result = child().await;
/// ```
"###
}
"####;
    assert_eq!(native_documentation(source), source);
}

#[test]
fn examples_keep_data_and_macro_matchers_but_strip_await_expressions() {
    let source = r##"/// ```rust
/// macro_rules! spelling {
///     (ready.await) => { "await" };
///     (ready) => { "plain" };
/// }
/// assert_eq!(spelling!(ready), "plain");
/// assert_eq!(".await".len(), 6);
/// let data = br#"start
/// .await
/// stop"#;
/// assert_eq!(reader.next().await?, data);
/// ```
pub fn sample() {}
"##;
    let expected = source.replace("reader.next().await?", "reader.next()?");
    assert_eq!(native_documentation(source), expected);
}

#[test]
fn a_raw_attribute_lookalike_is_still_module_data() {
    let source = r####"fn value() -> &'static str {
    r###"
doc = r#"
```rust
let result = child().await;
```
"#
"###
}
"####;
    assert_eq!(native_documentation(source), source);
}

#[test]
fn non_rust_and_mixed_docs_keep_their_data_and_attributes() {
    let source = r###"/// ```text
/// format().await
/// ```
/// ```rust
/// let text = r##"
/**
.await
*/
#[inline]
#[doc = ".await"]
/// "##;
/// assert!(text.contains(".await"));
/// ```
pub fn sample() {}
"###;
    assert_eq!(native_documentation(source), source);
}

#[test]
fn a_rust_example_may_span_several_doc_attributes() {
    let source = r##"/// ```no_run
/// # async fn read() {
/**let input = r#"
.await
"#;*/
#[inline]
#[doc = "let check = async |reader| reader.next().await;"]
/// assert!(matches!(check(reader).await, Some(value) if value == input));
/// # }
/// ```
pub fn sample() {}
"##;
    let expected = source
        .replace("# async fn", "# fn")
        .replace("async |reader|", "|reader|")
        .replace("next().await", "next()")
        .replace("check(reader).await", "check(reader)");
    assert_eq!(native_documentation(source), expected);
}

#[test]
fn conditional_docs_preserve_comments_and_opaque_macro_input() {
    let source = r###"#[cfg_attr(feature = "example", doc = r##"
```rust,no_run
use libtmux::tokio::Server;
use libtmux::tokio as api;
// Leave call().await and async |x| untouched.
let text = stringify!(call().await);
assert_eq!(call(). /* π */ await?, text);
assert!(matches!(result, libtmux::tokio::Reply::Ok(_)));
```
"##)]
pub fn sample() {}
"###;
    let expected = source
        .replace("libtmux::tokio", "libtmux::blocking")
        .replace(". /* π */ await?", " /* π */ ?");
    assert_eq!(native_documentation(source), expected);
}

#[test]
fn outer_data_survives_both_stages() {
    let source = r"async fn read() {
    let data = stringify! {
/// ```rust
/// child().await;
/// ```
    };
    send(data).await;
}
";
    let expected = transform(source).unwrap();
    assert_eq!(transform(&native_documentation(source)).unwrap(), expected);
    assert!(expected.contains("child().await;"));
    assert!(expected.contains("send(data);"));
}

#[test]
fn prose_and_rust_literals_have_different_rules() {
    let source = r#"/// See [`libtmux::tokio::Server`].
#[doc = "```rust\nassert_eq!(read().await, \"libtmux::tokio::Server\");\n```"]
pub fn sample() {}"#;
    let expected = source
        .replacen("libtmux::tokio", "libtmux::blocking", 1)
        .replace("read().await", "read()");
    let generated = native_documentation(source);
    assert_eq!(generated, expected);
    assert!(transform(&generated).is_err());
}

#[test]
fn an_inner_attribute_and_a_negated_condition_are_rust() {
    let source = "/// ```rust\r\n/// # #![allow(unused)]\r\n// boundary\r\n/// if !(ready(). /* π */ await) {}\r\n/// ```";
    assert_eq!(
        native_documentation(source),
        source.replace(". /* π */ await", " /* π */ ")
    );
}

#[test]
fn inner_and_conditional_headings_do_not_control_outer_docs() {
    for heading in [
        "//! # Cancel safety",
        "#[cfg_attr(any(), doc = \"# Cancel safety\")]",
    ] {
        let local = "/// Keep this.\npub struct S;";
        let source = format!("{heading}\n{local}");
        assert!(native_documentation(&source).contains(local));
    }
}

#[test]
fn a_local_assert_macro_owns_its_arguments() {
    let source = "/// ```rust
/// {
///     macro_rules! assert { (ready.await) => { 1 }; (ready) => { 2 }; }
///     assert_eq!(assert!(ready.await), 1);
/// }
/// custom::assert!(ready.await);
/// assert!(ready().await);
/// ```
pub fn sample() {}
";
    assert_eq!(
        native_documentation(source),
        source.replace("ready().await", "ready()")
    );
}

#[test]
fn an_awaited_block_keeps_its_own_return_scope() {
    let source = "/// ```rust
/// async fn load() -> u32 {
///     let n = async { return read().await; }.await;
///     n + 1
/// }
/// ```
pub fn sample() {}";
    let generated = native_documentation(source);
    assert!(generated.contains("let n = (|| { return read(); })();"));
}

#[test]
fn runtime_setup_inside_an_example_string_is_data() {
    let source = r##"/// ```rust
/// let raw = r#"
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// "#;
/// ```
pub fn sample() {}
"##;
    assert_eq!(native_documentation(source), source);
}

#[test]
fn decorated_block_docs_keep_their_decoration() {
    let source = "/**
 * ```rust
 * use libtmux::{tokio::Server};
 * assert_eq!(read().await, \".await\");
 * ```
 */
pub fn sample() {}";
    let expected = source
        .replace("tokio", "blocking")
        .replace("read().await", "read()");
    assert_eq!(native_documentation(source), expected);
}
