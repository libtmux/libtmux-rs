# Generate the option schema

The tmux option table supplies the option names, types, scopes and numeric
bounds used by the Rust clients. Run `just option-schema PATH/options-table.c`
with the matching `tmux.h` beside the table. Redirect the Rust output to
`crates/libtmux-core/src/options/generated.rs`, then run `cargo fmt --all`.
