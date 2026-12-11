//! Structural generation of the native blocking object model.

use std::fmt::Write as _;
use std::ops::Range;

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::parse::Parser as _;
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};

/// The driver module that holds the shared source. It shares its name with the runtime crate.
const SOURCE_DRIVER: &str = "tokio";
/// The driver module that receives the generated source.
const TARGET_DRIVER: &str = "blocking";
/// Spellings of the source driver module that must not survive generation.
const SOURCE_SPELLINGS: [&str; 3] = ["crate::tokio", "libtmux::tokio", "libtmux_tokio"];

/// Render runtime-neutral async source as native blocking source.
///
/// `crate::tokio` paths, in code, imports and macro arguments, map to `crate::blocking`. Any
/// other `tokio` identifier (the runtime crate, as in `tokio::spawn` or `::tokio::x`) and any
/// `crate::tokio` left in a string or documentation attribute are refused.
///
/// # Errors
///
/// Refuses invalid Rust and runtime-specific expressions requiring a native adapter.
pub fn transform(source: &str) -> Result<String, String> {
    let syntax = syn::parse_file(source).map_err(|error| error.to_string())?;
    let mut native = Native::default();
    native.visit_file(&syntax);
    if let Some(error) = native.errors.into_iter().next() {
        return Err(error);
    }
    native.edits.sort_by_key(|edit| edit.range.start);
    let mut generated = String::with_capacity(source.len());
    let mut position = 0;
    for edit in native.edits {
        if edit.range.start < position {
            return Err("overlapping native source transformations".to_owned());
        }
        generated.push_str(&source[position..edit.range.start]);
        generated.push_str(&edit.replacement);
        position = edit.range.end;
    }
    generated.push_str(&source[position..]);
    syn::parse_file(&generated).map_err(|error| error.to_string())?;
    let tokens = generated
        .parse::<TokenStream>()
        .map_err(|error| error.to_string())?;
    if let Err((line, what)) = surviving_driver(tokens) {
        let text = generated.lines().nth(line - 1).unwrap_or_default().trim();
        return Err(format!(
            "{what} requires a native adapter at line {line}: {text}"
        ));
    }
    Ok(generated)
}

/// Refuse any spelling of the source driver the rewrite left behind.
///
/// This is the only refusal: it sees every token of the output, including macro arguments,
/// attributes and literals. Plain comments keep their original spelling.
fn surviving_driver(tokens: TokenStream) -> Result<(), (usize, &'static str)> {
    for tree in tokens {
        match tree {
            TokenTree::Group(group) => surviving_driver(group.stream())?,
            TokenTree::Ident(ident) if ident == SOURCE_DRIVER => {
                return Err((ident.span().start().line, "runtime-specific path"));
            }
            TokenTree::Literal(literal) => {
                let text = literal.to_string();
                if SOURCE_SPELLINGS
                    .iter()
                    .any(|spelling| text.contains(spelling))
                {
                    return Err((literal.span().start().line, "runtime-specific text"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

struct Edit {
    range: Range<usize>,
    replacement: String,
}

#[derive(Default)]
struct Native {
    edits: Vec<Edit>,
    errors: Vec<String>,
}

impl Native {
    fn replace(&mut self, span: Span, replacement: &str) {
        self.replace_range(span.byte_range(), replacement);
    }

    fn replace_range(&mut self, range: Range<usize>, replacement: &str) {
        self.edits.push(Edit {
            range,
            replacement: replacement.to_owned(),
        });
    }

    fn test_item(&mut self, attrs: &[syn::Attribute], span: Span) -> bool {
        let test = attrs.iter().any(|attr| {
            attr.path()
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "test")
                || (attr.path().is_ident("cfg")
                    && matches!(&attr.meta, syn::Meta::List(meta) if {
                        let words = meta.tokens.to_string();
                        words == "test" || words.starts_with("all (test ,")
                    }))
        });
        if test {
            self.replace(span, "");
        }
        test
    }

    /// Map `crate::tokio` paths inside a macro's arguments, which syntax trees leave as tokens.
    fn macro_tokens(&mut self, tokens: TokenStream) {
        let tokens = tokens.into_iter().collect::<Vec<_>>();
        for (index, tree) in tokens.iter().enumerate() {
            match tree {
                TokenTree::Group(group) => self.macro_tokens(group.stream()),
                TokenTree::Ident(ident) if ident == "crate" => {
                    self.macro_path(&tokens[index + 1..]);
                }
                _ => {}
            }
        }
    }

    /// Map the path that follows a `crate` token, as `visit_path` maps a syntax-tree path.
    fn macro_path(&mut self, rest: &[TokenTree]) {
        let [first, second, TokenTree::Ident(driver), tail @ ..] = rest else {
            return;
        };
        if !(is_colon(first) && is_colon(second) && driver == SOURCE_DRIVER) {
            return;
        }
        self.replace(driver.span(), TARGET_DRIVER);
        if let [first, second, TokenTree::Ident(error), after @ ..] = tail {
            let longer =
                matches!(after, [first, second, ..] if is_colon(first) && is_colon(second));
            if is_colon(first) && is_colon(second) && error == "Error" && !longer {
                self.replace(error.span(), "ObjectError");
            }
        }
    }

    /// Walk an import, mapping the driver module.
    fn imports(&mut self, tree: &syn::UseTree, scope: Import) {
        match tree {
            syn::UseTree::Path(path) => {
                let scope = self.import_segment(&path.ident, scope);
                self.imports(&path.tree, scope);
            }
            syn::UseTree::Name(name) => {
                self.import_error(&name.ident, scope, "ObjectError as Error");
            }
            syn::UseTree::Rename(rename) => {
                self.import_error(&rename.ident, scope, "ObjectError");
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.imports(item, scope);
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }

    fn import_segment(&mut self, ident: &syn::Ident, scope: Import) -> Import {
        if ident == "crate" && scope == Import::Root {
            Import::Crate
        } else if ident == SOURCE_DRIVER && scope == Import::Crate {
            self.replace(ident.span(), TARGET_DRIVER);
            Import::Driver
        } else {
            Import::Other
        }
    }

    fn import_error(&mut self, ident: &syn::Ident, scope: Import, replacement: &str) {
        if ident == "Error" && scope == Import::Driver {
            self.replace(ident.span(), replacement);
        }
    }
}

fn is_colon(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Punct(punct) if punct.as_char() == ':')
}

/// Where an import segment sits relative to the source driver module.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Import {
    /// Before the first segment.
    Root,
    /// Directly beneath `crate`.
    Crate,
    /// Directly beneath `crate::tokio`, where the shared error type lives.
    Driver,
    /// Anywhere else.
    Other,
}

impl<'syntax> Visit<'syntax> for Native {
    fn visit_signature(&mut self, item: &'syntax syn::Signature) {
        if let Some(token) = item.asyncness {
            self.replace(token.span(), "");
        }
        visit::visit_signature(self, item);
    }

    fn visit_expr_await(&mut self, item: &'syntax syn::ExprAwait) {
        self.replace(item.dot_token.span(), "");
        self.replace(item.await_token.span(), "");
        self.visit_expr(&item.base);
    }

    fn visit_expr_async(&mut self, item: &'syntax syn::ExprAsync) {
        self.replace(item.async_token.span(), "");
        let body = item.block.brace_token.span.open().byte_range().start;
        self.replace_range(body..body, "|| ");
        self.visit_block(&item.block);
    }

    fn visit_expr_closure(&mut self, item: &'syntax syn::ExprClosure) {
        if let Some(token) = item.asyncness {
            self.replace(token.span(), "");
        }
        visit::visit_expr_closure(self, item);
    }

    fn visit_expr_macro(&mut self, item: &'syntax syn::ExprMacro) {
        let path = &item.mac.path;
        let joined = path.segments.len() == 2
            && path
                .segments
                .first()
                .is_some_and(|first| first.ident == "tokio")
            && path
                .segments
                .last()
                .is_some_and(|last| last.ident == "try_join");
        if !joined {
            visit::visit_expr_macro(self, item);
            return;
        }
        let arguments =
            match syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated
                .parse2(item.mac.tokens.clone())
            {
                Ok(arguments) => arguments,
                Err(error) => {
                    self.errors.push(error.to_string());
                    return;
                }
            };
        let syn::MacroDelimiter::Paren(delimiter) = &item.mac.delimiter else {
            self.errors
                .push("native discovery requires a parenthesised try_join".to_owned());
            return;
        };
        let delimiter = delimiter.span;
        self.replace(path.span(), "Result::<_, Error>::Ok");
        self.replace(item.mac.bang_token.span(), "");
        let open = delimiter.open().byte_range().end;
        self.replace_range(open..open, "(");
        for argument in &arguments {
            self.visit_expr(argument);
            let end = argument.span().byte_range().end;
            self.replace_range(end..end, "?");
        }
        let close = delimiter.close().byte_range().start;
        self.replace_range(close..close, ")");
    }

    fn visit_macro(&mut self, item: &'syntax syn::Macro) {
        self.macro_tokens(item.tokens.clone());
        visit::visit_macro(self, item);
    }

    fn visit_path(&mut self, item: &'syntax syn::Path) {
        let mut names = item.segments.iter().map(|segment| &segment.ident);
        let mapped = names.next().is_some_and(|first| first == "crate")
            && names.next().is_some_and(|driver| driver == SOURCE_DRIVER);
        if mapped {
            if let Some(driver) = item.segments.get(1) {
                self.replace(driver.ident.span(), TARGET_DRIVER);
            }
            let error = item
                .segments
                .last()
                .filter(|last| item.segments.len() == 3 && last.ident == "Error");
            if let Some(error) = error {
                self.replace(error.ident.span(), "ObjectError");
            }
        }
        visit::visit_path(self, item);
    }

    fn visit_path_segment(&mut self, item: &'syntax syn::PathSegment) {
        if item.ident == "AsyncFnOnce" {
            self.replace(item.ident.span(), "FnOnce");
        }
        visit::visit_path_segment(self, item);
    }

    fn visit_item_use(&mut self, item: &'syntax syn::ItemUse) {
        if self.test_item(&item.attrs, item.span()) {
            return;
        }
        self.imports(&item.tree, Import::Root);
        visit::visit_item_use(self, item);
    }

    fn visit_item_mod(&mut self, item: &'syntax syn::ItemMod) {
        if !self.test_item(&item.attrs, item.span()) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'syntax syn::ItemFn) {
        if !self.test_item(&item.attrs, item.span()) {
            visit::visit_item_fn(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'syntax syn::ImplItemFn) {
        if !self.test_item(&item.attrs, item.span()) {
            visit::visit_impl_item_fn(self, item);
        }
    }
}

/// Adapt API examples to calls on the blocking driver, preserving their assertions.
#[must_use]
pub fn native_documentation(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut section = false;
    let mut raw_doc = false;
    let mut fence = Vec::new();
    let mut in_fence = false;
    let mut runtime_wrapper = false;
    for line in source.lines() {
        let stripped = line.trim_start();
        let doc = stripped
            .strip_prefix("///")
            .map(|text| text.strip_prefix(' ').unwrap_or(text));
        if stripped.starts_with("doc = r#\"") {
            raw_doc = true;
        } else if raw_doc && stripped.starts_with("\"#") {
            raw_doc = false;
        }
        if doc.is_none() && !raw_doc {
            section = false;
        }
        let content = doc.unwrap_or(line);
        if doc.is_some() && content.starts_with("# ") && !in_fence {
            section = content == "# Cancel safety";
        }
        if section {
            continue;
        }
        if (doc.is_some() || raw_doc) && content.trim_start().starts_with("```") {
            if in_fence {
                fence.push(content.to_owned());
                let rendered = fence.join("\n");
                let indent = &line[..line.len() - stripped.len()];
                if !raw_doc && rendered.contains("::test::") {
                    let mut hashes = String::new();
                    while rendered.contains(&format!("\"{hashes}")) {
                        hashes.push('#');
                    }
                    let _ = writeln!(
                        output,
                        "{indent}#[cfg_attr(feature = \"test-support\", doc = r{hashes}\"\n{rendered}\n\"{hashes})]"
                    );
                } else {
                    for item in &fence {
                        if !raw_doc {
                            output.push_str(indent);
                            output.push_str("///");
                            if !item.is_empty() {
                                output.push(' ');
                            }
                        }
                        output.push_str(item);
                        output.push('\n');
                    }
                }
                fence.clear();
                runtime_wrapper = false;
            } else {
                fence.push(content.to_owned());
            }
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            match content.trim() {
                ".await" => continue,
                "# let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;" =>
                {
                    runtime_wrapper = true;
                    continue;
                }
                "# runtime.block_on(async {"
                | "# Ok::<(), Box<dyn std::error::Error>>(())"
                | "# })?;"
                    if runtime_wrapper =>
                {
                    continue;
                }
                _ => {}
            }
            fence.push(
                rename_driver(content)
                    .replace("# async fn ", "# fn ")
                    .replace("# pub async fn ", "# pub fn ")
                    .replace("async |", "|")
                    .replace(".await", ""),
            );
        } else if doc.is_some() {
            let updated = rename_driver(line)
                .replace("consults tmux is `async`", "consults tmux blocks")
                .replace("is `async`", "blocks");
            output.push_str(&updated);
            output.push('\n');
        } else {
            output.push_str(line);
            output.push('\n');
        }
    }
    output
}

/// Name the target driver where documentation names the source driver.
///
/// Covers example imports (`libtmux::tokio::...`) and intra-doc links (`crate::tokio::...`).
fn rename_driver(text: &str) -> String {
    let mut renamed = text.to_owned();
    for (from, to) in [
        ("libtmux::tokio", "libtmux::blocking"),
        ("crate::tokio", "crate::blocking"),
    ] {
        let mut next = String::with_capacity(renamed.len());
        let mut rest = renamed.as_str();
        while let Some(start) = rest.find(from) {
            let (head, tail) = rest.split_at(start);
            let after = &tail[from.len()..];
            next.push_str(head);
            let longer = after
                .chars()
                .next()
                .is_some_and(|character| character.is_alphanumeric() || character == '_');
            next.push_str(if longer { from } else { to });
            rest = after;
        }
        next.push_str(rest);
        renamed = next;
    }
    renamed
}

#[cfg(test)]
mod tests {
    use super::{native_documentation, transform};

    #[test]
    fn rewrites_calls_without_changing_literals_or_invariant_comments() {
        let source = r#"
use crate::tokio::{Command, Error};
// The action and its generation guard share one queue.
async fn send() -> Result<(), Error> {
    let marker = ".await async tokio::spawn";
    service(Command::new(marker)).await?;
    Ok(())
}
"#;
        let generated = transform(source).unwrap();
        assert!(!generated.contains("async fn"));
        assert!(!generated.contains(")).await"));
        assert!(generated.contains("ObjectError as Error"));
        assert!(generated.contains("\".await async tokio::spawn\""));
        assert!(generated.contains("// The action and its generation guard share one queue."));
        syn::parse_file(&generated).unwrap();
    }

    #[test]
    fn scoped_work_becomes_a_lazy_closure() {
        let generated = transform(
            "async fn scope(f: impl AsyncFnOnce(&u8) -> u8) { scoped(async move { create().await }, f).await; }",
        )
        .unwrap();
        assert!(generated.contains("impl FnOnce("));
        assert!(generated.contains("move || { create() }"));
        assert!(!generated.contains(".await"));
        syn::parse_file(&generated).unwrap();
    }

    #[test]
    fn drops_test_modules_and_refuses_unadapted_runtime_calls() {
        let generated = transform(
            "pub fn live() {} #[cfg(test)] mod tests { #[tokio::test] async fn test_it() { tokio::spawn(async {}); } }",
        )
        .unwrap();
        assert!(!generated.contains("mod tests"));
        assert!(!generated.contains("tokio::"));
        assert!(transform("async fn live() { tokio::spawn(async {}); }").is_err());
    }

    #[test]
    fn unicode_and_comments_between_await_tokens_survive() {
        let source =
            "async fn f() { let _ = \"π\"; child(). /* ownership lasts through reap */ await; }";
        let generated = transform(source).unwrap();
        assert!(generated.contains("\"π\""));
        assert!(generated.contains("/* ownership lasts through reap */"));
        assert!(!generated.contains(" await"));
        syn::parse_file(&generated).unwrap();
    }

    #[test]
    fn a_multiline_chain_preserves_the_calls_around_await() {
        let source = "/// ```
/// server.command()
///     .await
///     .expect(\"reply\");
/// ```
";
        let native = native_documentation(source);
        assert!(native.contains(
            "/// server.command()
///     .expect("
        ));
    }

    #[test]
    fn native_examples_preserve_fixture_assertions_without_the_runtime() {
        let docs = "/// # Examples\n/// ```\n/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;\n/// # runtime.block_on(async {\n/// let fixture = libtmux::tokio::test::TestServer::new().await?;\n/// assert!(fixture.server().is_alive().await);\n/// # Ok::<(), Box<dyn std::error::Error>>(())\n/// # })?;\n/// ```\n/// # Errors\n/// Refuses a stale pane.\npub async fn work() {}\n";
        let native = native_documentation(docs);
        assert!(native.contains("cfg_attr(feature = \"test-support\""));
        assert!(native.contains("let fixture = libtmux::blocking::test::TestServer::new()?;"));
        assert!(native.contains("assert!(fixture.server().is_alive());"));
        assert!(!native.contains("tokio::"));
        assert!(native.contains("# Errors"));
        assert!(native.contains("Refuses a stale pane."));
    }

    #[test]
    fn concurrent_discovery_becomes_ordered_native_calls() {
        let generated = transform(
            "use crate::Error; async fn read() -> Result<(u8, u8), Error> { let pair = tokio::try_join!(left(), /* each list keeps its error */ right())?; Ok(pair) }",
        )
        .unwrap();
        assert!(!generated.contains("tokio::"));
        assert!(generated.contains("left()?"));
        assert!(generated.contains("right()?"));
        assert!(generated.contains("/* each list keeps its error */"));
        syn::parse_file(&generated).unwrap();
    }

    #[test]
    fn async_block_comments_and_test_only_helpers_are_preserved_selectively() {
        let generated = transform(
            "impl Handle { #[cfg(test)] fn witness(&self) {} async fn run(&self) { scoped(async /* owns cleanup */ move { read().await }).await; } }",
        )
        .unwrap();
        assert!(generated.contains("/* owns cleanup */"));
        assert!(!generated.contains("witness"));
        assert!(generated.contains("move || { read() }"));
        syn::parse_file(&generated).unwrap();
    }

    #[test]
    fn inert_builder_examples_remain_executable_for_the_native_adapter() {
        let docs = "/// Build a handle.\n/// # Examples\n/// ```\n/// let server = libtmux::tokio::Server::builder().build()?;\n/// # Ok::<(), libtmux::tokio::Error>(())\n/// ```\npub struct Builder;\n";
        let native = native_documentation(docs);
        assert!(native.contains("/// ```"));
        assert!(native.contains("libtmux::blocking::Server::builder()"));
        assert!(native.contains("libtmux::blocking::Error"));
        assert!(!native.contains("libtmux::tokio"));
    }

    #[test]
    fn crate_tokio_paths_map_to_the_blocking_driver() {
        let generated = transform(
            "use crate::tokio::{Command, internal::core::Core};
             fn open(core: &crate::tokio::internal::core::Core) -> crate::tokio::Session { crate::tokio::Session::new(core) }",
        )
        .unwrap();
        assert!(generated.contains("use crate::blocking::{Command, internal::core::Core};"));
        assert!(generated.contains("&crate::blocking::internal::core::Core"));
        assert!(generated.contains("-> crate::blocking::Session"));
        assert!(generated.contains("crate::blocking::Session::new(core)"));
        assert!(!generated.contains("tokio"));
    }

    #[test]
    fn restricted_visibility_follows_the_driver() {
        let generated =
            transform("pub(in crate::tokio) struct Handle { pub(in crate::tokio) id: u8 } pub(crate) fn f() {}")
                .unwrap();
        assert!(generated.contains("pub(in crate::blocking) struct Handle"));
        assert!(generated.contains("pub(in crate::blocking) id: u8"));
        assert!(generated.contains("pub(crate) fn f()"));
        assert!(!generated.contains("tokio"));
    }

    #[test]
    fn the_driver_error_maps_to_the_shared_object_error() {
        let generated = transform(
            "use crate::tokio::Error;
             use crate::tokio::{Command, Error as Failure};
             use crate::{Shared, tokio::{Error as Nested}};
             fn f() -> Result<(), crate::tokio::Error> { g::<crate::tokio::Error>() }",
        )
        .unwrap();
        assert!(generated.contains("use crate::blocking::ObjectError as Error;"));
        assert!(generated.contains("use crate::blocking::{Command, ObjectError as Failure};"));
        assert!(generated.contains("blocking::{ObjectError as Nested}"));
        assert!(generated.contains("Result<(), crate::blocking::ObjectError>"));
        assert!(generated.contains("g::<crate::blocking::ObjectError>()"));
        let root = transform("use crate::Error; fn f(_: crate::Error) {}").unwrap();
        assert!(root.contains("use crate::Error;") && root.contains("_: crate::Error"));
    }

    #[test]
    fn driver_paths_inside_macros_map_too() {
        let generated = transform(
            "fn gone(error: &Error) -> bool { matches!(error, Error::Gone { kind: crate::tokio::ObjectKind::Pane, .. } | Error::Other(crate::tokio::Error)) }",
        )
        .unwrap();
        assert!(generated.contains("crate::blocking::ObjectKind::Pane"));
        assert!(generated.contains("Error::Other(crate::blocking::ObjectError)"));
        assert!(!generated.contains("tokio"));
    }

    #[test]
    fn the_runtime_crate_is_refused_wherever_it_is_named() {
        for source in [
            "async fn f() { tokio::spawn(async {}); }",
            "async fn f() { ::tokio::spawn(async {}); }",
            "use tokio::sync::Mutex;",
            "use ::tokio::sync::Mutex;",
            "use {std::fmt, tokio::sync::Mutex};",
            "use crate::tokio;",
            "fn f() { super::super::tokio::run(); }",
            "fn f() { crate::tokio::tokio::run(); }",
            "fn f() { run(tokio::time::sleep); }",
            "fn f() { m!(tokio::spawn); }",
            "fn f() { m!(::tokio::spawn); }",
        ] {
            let error = transform(source).unwrap_err();
            assert!(
                error.contains("requires a native adapter"),
                "{source}: {error}"
            );
        }
    }

    #[test]
    fn a_surviving_driver_spelling_is_refused() {
        for source in [
            "fn f() -> &'static str { \"crate::tokio::Server\" }",
            "//! See [`crate::tokio::Server`].\nfn f() {}",
            "#[doc = \"libtmux::tokio::Server\"]\nfn f() {}",
            "#[doc = \"libtmux_tokio::Server\"]\nfn f() {}",
        ] {
            let error = transform(source).unwrap_err();
            assert!(
                error.contains("requires a native adapter"),
                "{source}: {error}"
            );
        }
    }

    #[test]
    fn relative_paths_pass_through_unchanged() {
        let source = "use super::Server;
use super::super::{Error, tokio_adapter};
use self::inner::Value;
fn f(_: super::Error, _: self::inner::Value) -> super::super::Shared { super::run() }
";
        assert_eq!(transform(source).unwrap(), source);
    }

    #[test]
    fn examples_and_links_name_the_blocking_driver() {
        let docs = "/// See [`crate::tokio::Server`] and [`from_env`](crate::tokio::Server::from_env).\n/// ```\n/// use libtmux::tokio::{Error, Server};\n/// let server = libtmux::tokio::Server::builder().build()?;\n/// ```\n/// Not [`libtmux::tokio_stream`] or `crate::tokio_runtime`.\npub struct Handle;\n";
        let native = native_documentation(docs);
        assert!(native.contains("[`crate::blocking::Server`]"));
        assert!(native.contains("(crate::blocking::Server::from_env)"));
        assert!(native.contains("use libtmux::blocking::{Error, Server};"));
        assert!(native.contains("let server = libtmux::blocking::Server::builder()"));
        assert!(native.contains("[`libtmux::tokio_stream`] or `crate::tokio_runtime`"));
        assert!(!native.contains("libtmux::tokio::"));
        assert!(!native.contains("crate::tokio::"));
    }
}
