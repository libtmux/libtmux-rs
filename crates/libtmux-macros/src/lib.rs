//! Derive macros for libtmux filter expressions.
//!
//! Start from the [`libtmux` documentation][libtmux]: this crate is the
//! implementation of its `derive` feature, and a caller does not depend on it
//! directly.
//!
//! [libtmux]: https://docs.rs/libtmux

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

mod expand;
mod model;
mod parse;

use expand::expand_filterable;

#[doc = include_str!("filterable.md")]
#[proc_macro_derive(Filterable, attributes(filterable))]
pub fn derive_filterable(input: TokenStream) -> TokenStream {
    derive(input, None)
}

#[doc(hidden)]
#[doc = include_str!("filterable.md")]
#[proc_macro_derive(BlockingFilterable, attributes(filterable))]
pub fn blocking_filterable(input: TokenStream) -> TokenStream {
    derive(input, Some("libtmux-blocking"))
}

#[doc(hidden)]
#[doc = include_str!("filterable.md")]
#[proc_macro_derive(TokioFilterable, attributes(filterable))]
pub fn tokio_filterable(input: TokenStream) -> TokenStream {
    derive(input, Some("libtmux-tokio"))
}

#[doc(hidden)]
#[doc = include_str!("filterable.md")]
#[proc_macro_derive(FacadeFilterable, attributes(filterable))]
pub fn facade_filterable(input: TokenStream) -> TokenStream {
    derive(input, Some("libtmux"))
}

fn derive(input: TokenStream, provider: Option<&str>) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_filterable(&input, provider)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
