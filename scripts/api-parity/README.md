# Native runtime API parity

Maintainers run this checker when either native driver's public API changes.
CI runs the strict check after `just api-check` has checked the four public
baselines against rustdoc. The script reads those checked-in baselines; it
does not build Rust or start tmux.

Regenerate the public baselines, review their changes, then record the grouped
comparison:

```console
$ just api-parity
```

Check the inventory without claiming parity:

```console
$ just api-parity-inventory-check
```

Require full declared parity:

```console
$ just api-parity-check
```

The current surface is incomplete. A fresh inventory can pass its freshness
check while the strict requirement fails. Do not replace the strict CI step
with the freshness check to make an incomplete API look complete.

## Inputs and outputs

The script reads `docs/public-api.txt` and `Cargo.toml` from `libtmux-core`,
`libtmux-blocking`, `libtmux-tokio` and `libtmux`, source feature directives,
and `scripts/api-parity/mappings.json`. Every public record appears exactly
once in the grouped inventory. The JSON retains both native declarations,
explicit return types, raw status, mapping status and source fingerprints.

`crates/libtmux/docs/api-parity.json` is the machine-readable report, with
`schema_version = 1`. Its Markdown companion defines the counts, summarises
groups and lists missing blocking callable paths. Records include re-exports,
fields, variants and trait implementations: their count is not a count of
operations. The script never infers runtime behaviour equivalence.

Only `async fn` versus `fn` with otherwise equal normalised declarations is an
automatic allowance. Exact shared-core aliases resolve to their Cargo source;
similar names do not establish type identity. Native error types remain
distinct. Source feature fingerprints detect drift but do not establish each
item's minimal compiled feature profile. Missing profile and associated-item
evidence keeps the strict requirement red.

## Reviewed mappings

Each mapping names exact existing declarations, a reason and source evidence.
A declaration can be mapped once, and a changed declaration invalidates its
mapping. There are no namespace or prefix exemptions.

- `shared-core-export` verifies a facade route to the identical core export
  and the same workspace Cargo dependency in both native drivers and facade.
- `runtime-policy` covers individual blocking request policy declarations and
  companions whose Tokio base operation exists. It cannot waive a domain
  operation.
- `runtime-scheduling` covers the Tokio retry scheduler and its timeout type.
- `runtime-interface` covers standard native iteration traits only when the
  concrete receiver type exists in both drivers.
- `iterator-adapter` verifies the shared control notice payload and blocking
  `Iterator` adapter to `ControlEvents::next_notice`. Error and shutdown
  declarations remain separately visible.
- `closure-adapter` requires an actual callable on each side and checks its
  full signature after replacing only async closure traits and `async fn`.

Review mappings together with the source they cite. A new public operation
needs a real counterpart; adding a mapping does not implement it. New or
rewritten scripts also need the independent review described in
[SCRIPTS.md](../../.github/SCRIPTS.md).

## CLI contract

`--root PATH` selects a checkout; the default is the current directory.
`--record` writes both reports. `--check-inventory` checks freshness only.
`--require-parity`, also the default mode, checks freshness and declared
parity. Arguments override these built-in defaults; environment variables and
configuration files do not select a mode.

| Status | Meaning |
| --- | --- |
| 0 | Requested mode completed; freshness mode does not assert parity |
| 1 | Invalid input or mapping, stale reports, or incomplete strict parity |
| 2 | Invalid command-line arguments |

Human-readable status goes to stdout and failures go to stderr. Human wording
may change; the versioned JSON report is the machine interface. The script
writes only the two report files in record mode. Check modes are read-only.

Run the focused script tests:

```console
$ uv run --project scripts --locked pytest scripts/api-parity
```
