# Generate the option schema

The tmux option table supplies types, scopes, choices and numeric bounds.
Use the source versions recorded in `crates/libtmux-core/src/options.rs`.

```sh
just option-schema TMUX_3_7/options-table.c TMUX_3_8/options-table.c
```

The first table supplies ordinary option metadata and uses the `tmux.h`
beside it, plus older hook scopes. The second supplies the catalogue of
listed hooks. A single table supplies both. Redirect the Rust output to
`crates/libtmux-core/src/options/generated.rs`
and run `cargo fmt --all`.
