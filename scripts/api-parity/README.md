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

The strict requirement checks Tokio-to-native declared coverage in the
recorded feature profiles. A fresh inventory can pass its freshness check
while that requirement fails. Do not replace the strict CI step with the
freshness check to make an incomplete API look complete.

## Inputs and outputs

The script reads `docs/public-api.txt` and `Cargo.toml` from `libtmux-core`,
`libtmux-blocking`, `libtmux-tokio` and `libtmux`, source feature directives,
and `scripts/api-parity/mappings.json`. Every public record appears exactly
once in the grouped inventory. The JSON retains both native declarations,
explicit return types, raw status, mapping status and source fingerprints.

`crates/libtmux/docs/api-parity.json` is the machine-readable report, with
`schema_version = 2`. Its Markdown companion defines the counts, summarises
groups and lists missing blocking callable paths. Records include re-exports,
fields, variants and trait implementations: their count is not a count of
operations. The script never infers runtime behaviour equivalence.

Normalisation removes argument labels and the runtime namespace, resolves
shared aliases, and automatically permits only `async fn` versus `fn`.
Receiver ownership, bounds, inputs, outputs and errors remain compared.
Shared aliases require the same workspace Cargo core; similar names do not
establish type identity. Native additions remain visible without creating or
waiving a Tokio obligation. Missing profile and associated-item evidence
keeps the strict requirement red.

## Compiled feature profiles

The capture runner supplies a JSON file whose `profiles` array names the
profile, Cargo feature flags, physical target triple and both drivers. Each
driver has a `ledger` path and its paired `rustdoc` JSON path. Relative paths
resolve against that capture file. Required profiles are no-default,
default, each named public feature, all features, and control with plan when
both are available.

Record the compact evidence from physical captures:

```console
$ uv run scripts/api-parity/api_parity.py --record-profiles /absolute/path/captures.json
```

Replay and check without writing:

```console
$ uv run scripts/api-parity/api_parity.py --check-profiles /absolute/path/captures.json
```

The recorder re-extracts each public ledger from its paired rustdoc file,
checks the crate and exact target triple, and requires the all profile to
reproduce the checked-in baseline. It records presence bits against that
baseline, exceptions for declarations outside the all profile, and a hash of
every reconstructed physical ledger. Trait implementation associated types
come from rustdoc, including iterator and stream `Item` definitions.

`crates/libtmux/docs/api-profiles.json` contains source and manifest digests,
profile flags, compact declarations and associated types. It stores Linux
platform scope so identical public declarations compare across developer and
CI architectures. Exact triples remain in the physical capture artefacts.
The compact evidence does not duplicate the full ledgers or embed a git SHA.
Changing compiled source inputs, a presence bit, an associated type or a
physical ledger invalidates its check.

Recording profiles alone does not assert API coverage. The strict comparison
uses them separately and still fails for uncovered declarations or adapters.

## Reviewed mappings

Each mapping names exact existing declarations, a reason and source evidence.
A declaration can be mapped once, and a changed declaration invalidates its
mapping. There are no namespace or prefix exemptions.

- `shared-core-export` verifies a facade route to the identical core export
  and the same workspace Cargo dependency in both native drivers and facade.
- `iteration-adapter` pairs one concrete `Iterator` with its `Stream`
  counterpart. Its compiled `Item` payload and error types must agree;
  profile checks reject an absent counterpart or different associated type.
- `closure-adapter` requires an actual callable on each side and checks its
  full signature after replacing only async closure traits and `async fn`.

- `reader-adapter` verifies a blocking `Read` and Tokio `AsyncRead` bound.
  The other parameters, return value and error type must agree.

The policy covers closure, iteration and reader adapters.
Raw paths, fields, variants and implementations remain in the report, with
separate counts for source obligations and native additions. The declared
coverage verdict does not assert every unrecorded feature combination, other
target platforms or runtime behaviour.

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
