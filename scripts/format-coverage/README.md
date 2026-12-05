# Format coverage

Run `just format-coverage-check` to compare the Rust format catalogue with
its checked-in ledger. To compare the ledger with a tmux source checkout,
run `uv run scripts/format-coverage/format_coverage.py --check-source PATH`.
After reviewing upstream changes, `just format-coverage PATH` records them.
