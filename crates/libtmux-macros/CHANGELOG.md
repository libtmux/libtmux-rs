# Changelog

Notable changes to `libtmux-macros`. The format follows [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/), and the crate follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Before `1.0.0`, breaking changes land only on minor releases (`0.x.0`);
patch releases (`0.x.N`) stay backwards-compatible within the same minor
series. The changelog marks each break.

The crates are released together, so every release has a section here. Changes
that span crates, such as documentation, CI and release tooling, are in the
[main
changelog](https://github.com/libtmux/libtmux-rs/blob/master/CHANGELOG.md),
which a published crate cannot link by a relative path.

## Unreleased

## 0.4.8 - 2026-12-19

No entries for `libtmux-macros`.

## 0.4.7 - 2026-12-16

No entries for `libtmux-macros`.

## 0.4.6 - 2026-12-16

No entries for `libtmux-macros`.

## 0.4.5 - 2026-12-16

No entries for `libtmux-macros`.

## 0.4.4 - 2026-12-16

No entries for `libtmux-macros`.

## 0.4.3 - 2026-12-15

No entries for `libtmux-macros`.

## 0.4.2 - 2026-12-15

No entries for `libtmux-macros`.

## 0.4.1 - 2026-12-15

No entries for `libtmux-macros`.

## 0.4.0 - 2026-12-15

No entries for `libtmux-macros`.

## 0.3.1 - 2026-12-15

No entries for `libtmux-macros`.

## 0.3.0 - 2026-12-14

No entries for `libtmux-macros`.

## 0.3.0-alpha.1 - 2026-12-14

### Removed

- `#[derive(Filterable)]` no longer looks for the retired `libtmux-blocking`
  and `libtmux-tokio` packages. It resolves `libtmux-core` or `libtmux`, and
  `libtmux::Filterable` serves the `blocking` and `tokio` namespaces too. The
  hidden `BlockingFilterable` and `TokioFilterable` derives are removed.

## 0.2.0 - 2026-12-06

### Fixed

- `#[derive(Filterable)]` uses the query API of the package that exports it
  directly or through a facade namespace. Renamed Cargo dependencies retain
  their provider. (#208)

## 0.2.0-alpha.2 - 2026-12-06

No entries for `libtmux-macros`.

## 0.2.0-alpha.1 - 2026-11-29

### Changed

- `Filterable` derives work through `libtmux-core`, `libtmux-blocking`,
  `libtmux-tokio` or `libtmux`, including renamed dependencies. Enable
  `derive` on the package you use. Plain-value queries need no runtime.
  ([#187](https://github.com/libtmux/libtmux-rs/pull/187))

## 0.1.2 - 2026-11-01

No entries for `libtmux-macros`.

## 0.1.1 - 2026-10-31

No entries for `libtmux-macros`.

## 0.1.0 - 2026-10-25

No entries for `libtmux-macros`.

## 0.1.0-alpha.17 - 2026-10-24

No entries for `libtmux-macros`.

## 0.1.0-alpha.16 - 2026-10-18

No entries for `libtmux-macros`.

## 0.1.0-alpha.15 - 2026-09-27

No entries for `libtmux-macros`.

## 0.1.0-alpha.14 - 2026-09-27

No entries for `libtmux-macros`.

## 0.1.0-alpha.13 - 2026-09-26

No entries for `libtmux-macros`.

## 0.1.0-alpha.12 - 2026-09-19

No entries for `libtmux-macros`.

## 0.1.0-alpha.11 - 2026-09-12

No entries for `libtmux-macros`.

## 0.1.0-alpha.10 - 2026-09-07

No entries for `libtmux-macros`.

## 0.1.0-alpha.9 - 2026-08-31

### Fixed

- Recursive query derives retain their relation metadata. (#16)

## 0.1.0-alpha.8 - 2026-08-22

No entries for `libtmux-macros`.

## 0.1.0-alpha.7 - 2026-08-22

No entries for `libtmux-macros`.

## 0.1.0-alpha.6 - 2026-08-16

No entries for `libtmux-macros`.

## 0.1.0-alpha.5 - 2026-08-16

No entries for `libtmux-macros`.

## 0.1.0-alpha.4 - 2026-08-15

No entries for `libtmux-macros`.

## 0.1.0-alpha.3 - 2026-08-14

No entries for `libtmux-macros`.

## 0.1.0-alpha.2 - 2026-08-14

No entries for `libtmux-macros`.

## 0.1.0-alpha.1 - 2026-08-13

No entries for `libtmux-macros`.
