//! Structural generation of the native blocking object model.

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
        self.replace_range(
            item.async_token.span().byte_range().start
                ..item.block.brace_token.span.open().byte_range().start,
            if item.capture.is_some() {
                "move || "
            } else {
                "|| "
            },
        );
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
}

/// Keep the shared API contracts without copying its async examples and tests.
#[must_use]
pub fn native_documentation(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut omit = false;
    let mut example = false;
    for line in source.lines() {
        let content = line.trim_start();
        if let Some(doc) = content.strip_prefix("///") {
            let heading = doc.trim();
            if heading.starts_with("```") {
                example = !example;
                continue;
            }
            if example {
                continue;
            }
            if heading.starts_with("# ") {
                omit = matches!(heading, "# Examples" | "# Cancel safety");
            }
            if omit {
                continue;
            }
            output.push_str(
                &line
                    .replace("libtmux_tokio", "libtmux_blocking")
                    .replace("crate::Error", "crate::ObjectError")
                    .replace("is `async`", "blocks")
                    .replace("consults tmux is `async`", "consults tmux blocks"),
            );
        } else {
            omit = false;
            example = false;
            output.push_str(line);
        }
        output.push('\n');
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
    fn native_docs_keep_errors_and_omit_whole_async_examples() {
        let docs = "/// Do work.\n/// # Examples\n/// ```\n/// # async fn hidden() {\n/// tokio::spawn(async {});\n/// # }\n/// ```\n/// # Errors\n/// Refuses a stale pane.\npub async fn work() {}\n";
        let native = native_documentation(docs);
        assert!(!native.contains("tokio::"));
        assert!(!native.contains("hidden"));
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
}
