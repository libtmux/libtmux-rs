use proc_macro2::Span;
use syn::parse::Parser as _;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, LitStr, Meta, Pat, Token, UseTree};

use super::{SOURCE_DRIVER, TARGET_DRIVER};

/// Adapt API examples to calls on the blocking driver, preserving their assertions.
#[must_use]
pub fn native_documentation(source: &str) -> String {
    let mut attributes = Attributes::default();
    if let Ok(file) = syn::parse_str::<syn::File>(source) {
        attributes.visit_file(&file);
    } else if let Ok(docs) = Attribute::parse_outer.parse_str(source) {
        attributes.0 = docs;
    } else {
        return source.to_owned();
    }

    let mut output = source.to_owned();
    attributes
        .0
        .sort_by_key(|attr| attr.span().byte_range().start);
    let groups = attributes.0.chunk_by(|a, b| {
        // An inner doc describes the enclosing module. Conditional text
        // cannot open a fence or section in the unconditional examples.
        if std::mem::discriminant(&a.style) != std::mem::discriminant(&b.style)
            || a.path().is_ident("cfg_attr")
            || b.path().is_ident("cfg_attr")
        {
            return false;
        }
        let gap = &source[a.span().byte_range().end..b.span().byte_range().start];
        gap.trim().is_empty()
            || gap
                .parse::<proc_macro2::TokenStream>()
                .is_ok_and(|ts| ts.is_empty())
    });
    for group in groups.rev() {
        adapt_group(source, group, &mut output);
    }
    output
}

#[derive(Default)]
struct Attributes(Vec<Attribute>);

impl<'a> Visit<'a> for Attributes {
    fn visit_attribute(&mut self, attr: &'a Attribute) {
        self.0.push(attr.clone());
    }
}

fn doc_literals(meta: &Meta, docs: &mut Vec<LitStr>) {
    match meta {
        Meta::NameValue(attr) if attr.path.is_ident("doc") => {
            if let Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) = &attr.value
            {
                docs.push(text.clone());
            }
        }
        Meta::List(list) if list.path.is_ident("cfg_attr") => {
            if let Ok(args) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            {
                for nested in args.iter().skip(1) {
                    doc_literals(nested, docs);
                }
            }
        }
        _ => {}
    }
}

struct Line {
    text: String,
    kind: Kind,
    prefix: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    OuterComment,
    Other,
    Omit,
    Fixture,
}

// rustdoc joins attributes on the same item, even across unrelated attributes.
fn adapt_group(source: &str, attrs: &[Attribute], output: &mut String) {
    let mut docs = Vec::new();
    for attr in attrs {
        doc_literals(&attr.meta, &mut docs);
    }
    let mut lines = Vec::new();
    let mut parts = Vec::new();
    for lit in docs {
        let start = lines.len();
        let range = lit.span().byte_range();
        let raw = &source[range.clone()];
        let kind = if raw.starts_with("///") {
            Kind::OuterComment
        } else {
            Kind::Other
        };
        let value = lit.value();
        let decorated = raw.starts_with("/*")
            && value
                .lines()
                .skip(1)
                .all(|line| line.trim().is_empty() || line.trim_start().starts_with('*'));
        for (index, line) in value.split('\n').enumerate() {
            let offset = if decorated && index > 0 {
                line.find('*').map_or(0, |star| star + 1)
            } else {
                0
            };
            let (prefix, text) = line.split_at(offset);
            lines.push(Line {
                text: text.to_owned(),
                kind,
                prefix: prefix.to_owned(),
            });
        }
        parts.push((range, value, start..lines.len()));
    }
    adapt_markdown(&mut lines);
    for (mut range, original, indices) in parts.into_iter().rev() {
        let raw = &source[range.clone()];
        let lines = &lines[indices];
        let text = lines
            .iter()
            .filter(|line| line.kind != Kind::Omit)
            .map(|line| format!("{}{}", line.prefix, line.text))
            .collect::<Vec<_>>()
            .join("\n");
        if text == original && lines[0].kind != Kind::Omit {
            continue;
        }
        let rendered = if raw.starts_with("///") || raw.starts_with("//!") {
            if raw.ends_with('\r') && lines[0].kind != Kind::Omit {
                range.end -= 1;
            }
            match lines[0].kind {
                Kind::Omit => {
                    let start = source[..range.start].rfind('\n').map_or(0, |n| n + 1);
                    if source[start..range.start].trim().is_empty()
                        && source[range.end..].starts_with('\n')
                    {
                        range = start..range.end + 1;
                    }
                    String::new()
                }
                Kind::Fixture => text,
                _ => format!("{}{text}", &raw[..3]),
            }
        } else if raw.starts_with("/*") {
            format!("{}{text}*/", &raw[..3])
        } else if let Some(raw) = raw.strip_prefix('r') {
            raw_literal(&text, raw.split('"').next().unwrap_or_default())
        } else {
            LitStr::new(&text, Span::call_site()).token().to_string()
        };
        output.replace_range(range, &rendered);
    }
}

fn raw_literal(text: &str, hashes: &str) -> String {
    let mut hashes = hashes.to_owned();
    while text.contains(&format!("\"{hashes}")) {
        hashes.push('#');
    }
    format!("r{hashes}\"{text}\"{hashes}")
}

fn adapt_markdown(lines: &mut [Line]) {
    let mut cancel_safety = false;
    let mut index = 0;
    while index < lines.len() {
        let content = lines[index].text.trim_start();
        if content.starts_with("# ") {
            cancel_safety = content == "# Cancel safety";
        }
        if cancel_safety {
            lines[index].kind = Kind::Omit;
        } else if content.starts_with("```") || content.starts_with("~~~") {
            let info = content.trim_start_matches(char::from(content.as_bytes()[0]));
            let fence = &content[..content.len() - info.len()];
            let Some(end) = lines[index + 1..]
                .iter()
                .position(|line| line.text.trim() == fence)
            else {
                break;
            };
            let end = index + 1 + end;
            let language = info.trim().split([',', ' ']).next().unwrap_or_default();
            if matches!(
                language,
                "" | "rust"
                    | "no_run"
                    | "compile_fail"
                    | "should_panic"
                    | "ignore"
                    | "edition2015"
                    | "edition2018"
                    | "edition2021"
                    | "edition2024"
            ) {
                adapt_example(&mut lines[index..=end]);
            }
            index = end;
        } else {
            lines[index].text = rename_driver(&lines[index].text).replace("is `async`", "blocks");
        }
        index += 1;
    }
}

fn adapt_example(fence: &mut [Line]) {
    let last = fence.len() - 1;
    let lines = &mut fence[1..last];
    let mut source = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut rust = source.clone();
    // Mask rustdoc's hidden-line marker without changing any byte offsets.
    let mut offset = 0;
    for line in source.split('\n') {
        let trimmed = line.trim_start();
        if trimmed == "#" || trimmed.starts_with("# ") || trimmed.starts_with("##") {
            let marker = offset + line.len() - trimmed.len();
            rust.replace_range(marker..=marker, " ");
        }
        offset += line.len() + 1;
    }
    let parse_example = |input: syn::parse::ParseStream<'_>| {
        Attribute::parse_inner(input)?;
        syn::Block::parse_within(input)
    };
    let Ok(statements) = parse_example.parse_str(&rust) else {
        return;
    };
    let mut example = Example {
        lines,
        ..Example::default()
    };
    for stmt in &statements {
        example.visit_stmt(stmt);
    }
    example
        .edits
        .sort_by_key(|(span, _)| span.byte_range().start);
    for (span, replacement) in example.edits.into_iter().rev() {
        let mut range = span.byte_range();
        if &source[range.clone()] == "async" && source[range.end..].starts_with(' ') {
            range.end += 1;
        }
        source.replace_range(range, replacement);
    }
    for (line, text) in example.lines.iter_mut().zip(source.split('\n')) {
        if line.text.trim() == ".await" && text.trim().is_empty() {
            line.kind = Kind::Omit;
        }
        text.clone_into(&mut line.text);
    }
    if example.fixture
        && fence
            .iter()
            .all(|line| matches!(line.kind, Kind::OuterComment | Kind::Omit))
    {
        let rendered = fence
            .iter()
            .filter(|line| line.kind != Kind::Omit)
            .map(|line| line.text.strip_prefix(' ').unwrap_or(&line.text))
            .collect::<Vec<_>>()
            .join("\n");
        let doc = raw_literal(&format!("\n{rendered}\n"), "");
        fence[0].text = format!("#[cfg_attr(feature = \"test-support\", doc = {doc})]");
        fence[0].kind = Kind::Fixture;
        for line in &mut fence[1..] {
            line.kind = Kind::Omit;
        }
    }
}

#[derive(Default)]
struct Example<'a> {
    lines: &'a mut [Line],
    edits: Vec<(Span, &'static str)>,
    fixture: bool,
    local_macros: Vec<syn::Ident>,
}

impl Example<'_> {
    fn import(&mut self, tree: &UseTree, in_driver: bool) {
        let (name, child) = match tree {
            UseTree::Path(path) => (&path.ident, Some(&*path.tree)),
            UseTree::Name(name) => (&name.ident, None),
            UseTree::Rename(rename) => (&rename.ident, None),
            UseTree::Group(group) => {
                for branch in &group.items {
                    self.import(branch, in_driver);
                }
                return;
            }
            UseTree::Glob(_) => return,
        };
        if in_driver {
            self.fixture |= name == "test";
        } else if name == SOURCE_DRIVER {
            self.edits.push((name.span(), TARGET_DRIVER));
            if let Some(child) = child {
                self.import(child, true);
            }
        }
    }
}

impl<'a> Visit<'a> for Example<'_> {
    fn visit_signature(&mut self, sig: &'a syn::Signature) {
        if let Some(token) = sig.asyncness {
            self.edits.push((token.span(), ""));
        }
        visit::visit_signature(self, sig);
    }

    fn visit_expr_closure(&mut self, closure: &'a syn::ExprClosure) {
        if let Some(token) = closure.asyncness {
            self.edits.push((token.span(), ""));
        }
        visit::visit_expr_closure(self, closure);
    }

    fn visit_expr_await(&mut self, item: &'a syn::ExprAwait) {
        if let Expr::Async(block) = &*item.base {
            // Keep return and ? local to the block.
            self.edits.push((
                block.async_token.span(),
                if block.capture.is_some() {
                    "(move || "
                } else {
                    "(|| "
                },
            ));
            if let Some(capture) = block.capture {
                self.edits.push((capture.span(), ""));
            }
            self.edits.push((item.dot_token.span(), ")"));
            self.edits.push((item.await_token.span(), "()"));
        } else {
            self.edits.push((item.dot_token.span(), ""));
            self.edits.push((item.await_token.span(), ""));
        }
        self.visit_expr(&item.base);
    }

    fn visit_expr_method_call(&mut self, item: &'a syn::ExprMethodCall) {
        if item.method == "block_on" {
            let start = item.span().start().line - 1;
            let end = item.span().end().line - 1;
            if start > 0
                && end > start + 1
                && self.lines[start - 1].text.trim()
                    == "# let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;"
                && self.lines[start].text.trim() == "# runtime.block_on(async {"
                && self.lines[end - 1].text.trim() == "# Ok::<(), Box<dyn std::error::Error>>(())"
                && self.lines[end].text.trim() == "# })?;"
            {
                for i in [start - 1, start, end - 1, end] {
                    self.lines[i].kind = Kind::Omit;
                }
            } else if start > 1
                && end + 2 < self.lines.len()
                && self.lines[start - 2].text.trim()
                    == "# let result: Result<(), Box<dyn std::error::Error>> = (|| {"
                && self.lines[start - 1].text.trim()
                    == "# let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;"
                && self.lines[start].text.trim() == "# runtime.block_on(async {"
                && self.lines[end - 1].text.trim() == "# Ok(())"
                && self.lines[end].text.trim() == "# })"
                && self.lines[end + 1].text.trim() == "# })();"
                && self.lines[end + 2].text.trim() == "# assert!(result.is_ok(), \"{result:?}\");"
            {
                for i in [start - 1, start, end] {
                    self.lines[i].kind = Kind::Omit;
                }
            }
        }
        visit::visit_expr_method_call(self, item);
    }

    fn visit_path(&mut self, path: &'a syn::Path) {
        let mut segments = path.segments.iter().map(|seg| &seg.ident);
        if segments
            .next()
            .is_some_and(|root| root == "libtmux" || root == "crate")
        {
            if let Some(driver) = segments.next().filter(|driver| *driver == SOURCE_DRIVER) {
                self.edits.push((driver.span(), TARGET_DRIVER));
                self.fixture |= segments.next().is_some_and(|name| name == "test");
            }
        }
        visit::visit_path(self, path);
    }

    fn visit_use_path(&mut self, path: &'a syn::UsePath) {
        if path.ident == "libtmux" || path.ident == "crate" {
            self.import(&path.tree, false);
        } else {
            visit::visit_use_path(self, path);
        }
    }

    fn visit_block(&mut self, block: &'a syn::Block) {
        let outer = self.local_macros.len();
        visit::visit_block(self, block);
        self.local_macros.truncate(outer);
    }

    fn visit_item_macro(&mut self, item: &'a syn::ItemMacro) {
        if let Some(name) = &item.ident {
            self.local_macros.push(name.clone());
        } else {
            visit::visit_item_macro(self, item);
        }
    }

    fn visit_macro(&mut self, item: &'a syn::Macro) {
        self.visit_path(&item.path);
        // A local macro can match the spelling of an expression as data.
        let mut path = item.path.segments.iter().map(|segment| &segment.ident);
        let name = match (path.next(), path.next(), path.next()) {
            (Some(name), None, _) if !self.local_macros.contains(name) => name,
            (Some(root), Some(name), None) if root == "std" || root == "core" => name,
            _ => return,
        };
        match name.to_string().as_str() {
            "assert" | "assert_eq" | "assert_ne" | "debug_assert" | "debug_assert_eq"
            | "debug_assert_ne" => {
                if let Ok(args) =
                    item.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
                {
                    for arg in &args {
                        self.visit_expr(arg);
                    }
                }
            }
            "matches" => {
                if let Ok((value, pattern, guard)) = item.parse_body_with(match_args) {
                    self.visit_expr(&value);
                    self.visit_pat(&pattern);
                    if let Some(guard) = guard {
                        self.visit_expr(&guard);
                    }
                }
            }
            _ => {}
        }
    }
}

fn match_args(input: syn::parse::ParseStream<'_>) -> syn::Result<(Expr, Pat, Option<Expr>)> {
    let value = input.parse()?;
    input.parse::<Token![,]>()?;
    let pattern = Pat::parse_multi_with_leading_vert(input)?;
    let guard = if input.parse::<Option<Token![if]>>()?.is_some() {
        Some(input.parse()?)
    } else {
        None
    };
    input.parse::<Option<Token![,]>>()?;
    Ok((value, pattern, guard))
}

fn rename_driver(text: &str) -> String {
    let mut renamed = text.to_owned();
    for (from, to) in [
        ("libtmux::tokio", "libtmux::blocking"),
        ("crate::tokio", "crate::blocking"),
    ] {
        let original = renamed.clone();
        for (start, _) in original.rmatch_indices(from) {
            let end = start + from.len();
            if !original[end..].starts_with(|ch: char| ch.is_alphanumeric() || ch == '_') {
                renamed.replace_range(start..end, to);
            }
        }
    }
    renamed
}
