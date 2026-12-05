//! Structural generation of the native blocking object model.

use std::fmt::Write as _;
use std::ops::Range;

use proc_macro2::{Span, TokenStream, TokenTree};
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
                rewrite_doc_awaits(&mut fence);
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
                    .replace("async |", "|"),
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

fn await_tokens(tokens: TokenStream, operators: &mut Vec<(Range<usize>, Range<usize>)>) {
    let mut dot = None;
    for token in tokens {
        let previous = dot.take();
        match token {
            TokenTree::Group(group) => await_tokens(group.stream(), operators),
            TokenTree::Punct(punct) if punct.as_char() == '.' => {
                dot = Some(punct.span().byte_range());
            }
            TokenTree::Ident(ident) if ident == "await" => {
                if let Some(dot) = previous {
                    operators.push((dot, ident.span().byte_range()));
                }
            }
            _ => {}
        }
    }
}

fn rewrite_doc_awaits(fence: &mut Vec<String>) {
    let source = fence[1..].join("\n");
    let Ok(tokens) = source.parse::<TokenStream>() else {
        return;
    };
    let mut operators = Vec::new();
    await_tokens(tokens, &mut operators);
    if operators.is_empty() {
        return;
    }

    let mut continuations = Vec::new();
    let mut adapted = String::with_capacity(source.len());
    let mut position = 0;
    for (dot, keyword) in operators {
        let line = source[..dot.start].rfind('\n').map_or(0, |start| start + 1);
        let gap = &source[dot.end..keyword.start];
        if source[line..dot.start].trim().is_empty() && gap.trim().is_empty() && !gap.contains('\n')
        {
            continuations.push(source[..line].lines().count());
        }
        adapted.push_str(&source[position..dot.start]);
        adapted.push_str(gap);
        position = keyword.end;
    }
    adapted.push_str(&source[position..]);

    fence.truncate(1);
    for (number, line) in adapted.split('\n').enumerate() {
        if continuations.contains(&number) {
            let suffix = line.trim();
            if suffix.is_empty() || join_await_punctuation(fence, suffix) {
                continue;
            }
        }
        fence.push(line.to_owned());
    }
}

fn join_await_punctuation(fence: &mut [String], suffix: &str) -> bool {
    if !suffix
        .chars()
        .all(|character| matches!(character, '?' | ';' | ',' | ')' | ']' | '}'))
    {
        return false;
    }
    let Some(previous) = fence.last_mut() else {
        return false;
    };
    // Moving punctuation into a comment or hidden setup would change the example.
    let preceding = previous.trim();
    if preceding.is_empty() || preceding.starts_with(['#', '`']) || preceding.contains("//") {
        return false;
    }
    previous.truncate(previous.trim_end().len());
    previous.push_str(suffix);
    true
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
/// server.send()
///     .await?;
/// server.flush()
///     .await;
/// ```
";
        let native = native_documentation(source);
        assert!(native.contains(
            "/// server.command()
///     .expect("
        ));
        assert!(native.contains("/// server.send()?;"));
        assert!(native.contains("/// server.flush();"));
    }

    #[test]
    fn native_examples_preserve_await_spelling_inside_strings_and_comments() {
        let docs = r##"/// ```
/// let value = "first
///     .await?;
/// ";
/// let raw = r#"
/// .await
/// "#;
/// // Describe `.await` for the reader.
/// ```
pub struct Witness;
"##;
        assert_eq!(native_documentation(docs), docs);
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
