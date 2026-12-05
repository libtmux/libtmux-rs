//! Structural generation of the native blocking object model.

use std::fmt::Write as _;
use std::ops::Range;

use proc_macro2::Span;
use quote::ToTokens as _;
use syn::parse::Parser as _;
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};

/// Render runtime-neutral async source as native blocking source.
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
    Ok(generated)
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

    fn imports(&mut self, tree: &syn::UseTree) {
        match tree {
            syn::UseTree::Path(path) => self.imports(&path.tree),
            syn::UseTree::Name(name) if name.ident == "Error" => {
                self.replace(name.ident.span(), "ObjectError as Error");
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.imports(item);
                }
            }
            _ => {}
        }
    }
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

    fn visit_trait_bound(&mut self, item: &'syntax syn::TraitBound) {
        let segments = &item.path.segments;
        if segments.len() == 3
            && segments
                .iter()
                .zip(["tokio", "io", "AsyncRead"])
                .all(|(segment, name)| segment.ident == name)
        {
            self.replace(item.path.span(), "std::io::Read");
        } else {
            visit::visit_trait_bound(self, item);
        }
    }

    fn visit_path(&mut self, item: &'syntax syn::Path) {
        if item
            .segments
            .first()
            .is_some_and(|first| first.ident == "tokio")
        {
            self.errors.push(format!(
                "runtime-specific path requires a native adapter: {}",
                item.to_token_stream()
            ));
            return;
        }
        if item.segments.len() == 2
            && item
                .segments
                .first()
                .is_some_and(|first| first.ident == "crate")
            && item
                .segments
                .last()
                .is_some_and(|last| last.ident == "Error")
        {
            if let Some(last) = item.segments.last() {
                self.replace(last.ident.span(), "ObjectError");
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
        if matches!(&item.tree, syn::UseTree::Path(path) if path.ident == "crate") {
            self.imports(&item.tree);
        }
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
                content
                    .replace("libtmux_tokio", "libtmux_blocking")
                    .replace("# async fn ", "# fn ")
                    .replace("async |", "|")
                    .replace(".await", ""),
            );
        } else if doc.is_some() {
            let updated = line
                .replace("libtmux_tokio", "libtmux_blocking")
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

#[cfg(test)]
mod tests {
    use super::{native_documentation, transform};

    #[test]
    fn rewrites_calls_without_changing_literals_or_invariant_comments() {
        let source = r#"
use crate::{Command, Error};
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
        let docs = "/// # Examples\n/// ```\n/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;\n/// # runtime.block_on(async {\n/// let fixture = libtmux_tokio::test::TestServer::new().await?;\n/// assert!(fixture.server().is_alive().await);\n/// # Ok::<(), Box<dyn std::error::Error>>(())\n/// # })?;\n/// ```\n/// # Errors\n/// Refuses a stale pane.\npub async fn work() {}\n";
        let native = native_documentation(docs);
        assert!(native.contains("cfg_attr(feature = \"test-support\""));
        assert!(native.contains("let fixture = libtmux_blocking::test::TestServer::new()?;"));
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
        let docs = "/// Build a handle.\n/// # Examples\n/// ```\n/// let server = libtmux_tokio::Server::builder().build()?;\n/// # Ok::<(), libtmux_tokio::Error>(())\n/// ```\npub struct Builder;\n";
        let native = native_documentation(docs);
        assert!(native.contains("/// ```"));
        assert!(native.contains("libtmux_blocking::Server::builder()"));
        assert!(native.contains("libtmux_blocking::Error"));
        assert!(!native.contains("libtmux_tokio"));
    }
}
