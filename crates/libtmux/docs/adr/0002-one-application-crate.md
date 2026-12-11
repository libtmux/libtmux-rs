# ADR 0002: Offer both native clients from one application crate

**Proposed, 9 December 2026.** `libtmux` should be the one application package.
It offers the native blocking client by default, as the root `libtmux::Server`
and as `libtmux::blocking`, and the native Tokio client as `libtmux::tokio`
behind an additive feature. `libtmux-core` stays an independent package.
`libtmux-blocking` and `libtmux-tokio` are retired. This record supersedes the
packaging decision of [ADR 0001](0001-native-blocking-and-tokio.md). Its
operation, identity, effect and control decisions stand, and so does its native
blocking supervision.

## Context

ADR 0001 separated the clients into `libtmux-blocking` and `libtmux-tokio`
beside `libtmux-core`, and let `libtmux` re-export either behind a feature. A
study on 9 December 2026 of the repository at 0.2.0
([commit `244fc230`][release]) and of comparable libraries found the
following.

- The facade already had additive `blocking` and `tokio` features, yet the
  rendered `pane_by_key` example on both facade `Server` pages imported
  `libtmux_tokio` or `libtmux_blocking`. Copying the Tokio example into a
  consumer that depends on `libtmux` with only the `tokio` feature failed with
  E0432, because that consumer has no dependency by that name.
- [Cargo unifies features][unification] requested for the same dependency
  in a build. Both clients compile as modules of one crate when the graph
  enables both features. Separate packages had separate compilation units.
  The [lockfile resolver][resolver] considers optional features, so a
  `Cargo.lock` entry can outlast the feature selection of a particular build.
- In 0.1.2 a ready reply waited until a blocking caller entered Tokio again. A
  dedicated worker restored progress while the caller was idle and linked Tokio
  into scripts. The native blocking supervisor that ADR 0001 chose stays.
- Both in-tree applications, `tmux-mcp` and `tmux-workspace`, use the Tokio
  client. No in-tree program depended on `libtmux-blocking` directly. ADR 0001
  said separate packages let the CLI and MCP select and audit their driver
  dependencies independently, and no in-tree program used that choice.
- A blocking `sessions()?` compiles inside an `async fn`, where it blocks the
  runtime thread. A mixed example therefore writes `libtmux::blocking::` or
  `libtmux::tokio::` paths in full.

| Library | Shape | What it suggests here |
| --- | --- | --- |
| Ratatui | An application facade and `ratatui-core` for widget authors | Keep `libtmux-core` separate for consumers that need only the shared values |
| Redis | One configuration produces synchronous or asynchronous connections | One server configuration builds either client |
| ZeroStack SDK 1.0 | `Command::run_async` beside `run`, behind an `async` feature | Both drivers in one package, selected by feature |
| Quinn, tokio-tungstenite | Protocol state shared, I/O per driver | Core owns the shared state and each driver owns its I/O |
| reqwest, postgres | Tokio behind a blocking API | Rejected: a script would link Tokio |

## Decision

| Package | Responsibility |
| --- | --- |
| `libtmux-core` | Unchanged from ADR 0001: byte-preserving arguments and text, IDs, daemon-bound keys, snapshots, command preparation, reply decoding, version rules and plan steps. It performs no I/O and has no dependency on either client. |
| `libtmux` | The application crate. It re-exports the shared values and owns runtime selection, the root `Server` and the two driver modules. |
| `libtmux::blocking` | Feature `blocking`, on by default. Native blocking subprocesses, deadlines, cleanup and a persistent control reader. The root `libtmux::Server` is `blocking::Server`. |
| `libtmux::tokio` | Feature `tokio`, additive. Tokio subprocess supervision, cancellation, persistent control I/O and fallible streams on the caller's runtime. It leaves the root `Server` alone. |
| `libtmux-blocking`, `libtmux-tokio` | Retired. Their code lives in the two modules, and neither package receives another release. |

The modules do not name each other. They share keys, receipts and operations
through `libtmux-core`, so a pane key from the blocking client reaches
`tokio::Server` unchanged. A build with `blocking` and without `tokio` must
have no `tokio` in its normal dependency graph. A build with `tokio` alone has
no root `Server`.

### Shared configuration

At 0.2.0 the blocking `Server::at` applied a 5-second request deadline and
returned `std::io::Error`. Both drivers get `Server::at` with one contract:
it returns `libtmux::Error` and starts from a 30-second deadline, 32 MiB of
stdout and 1 MiB of stderr per command.

A mixed application configures the server once. `ServerConfig::at(socket)`
collects the socket and budgets, and `.blocking()?` or `.tokio()?` builds the
client. Per-request options inherit the client policy for each limit they
leave unset.

## Alternatives and consequences

Keeping four packages preserves the package boundary. It also keeps what this
record removes: separate documentation for each client, a derive that resolves
more than one client crate name, and two more steps in the release order.
Running a private Tokio runtime behind the blocking API shares one
implementation and puts Tokio in every script, as the 0.1.2 bridge did.

- **One documentation tree.** A rendered example imports the package its
  reader depends on, and one public API inventory covers both clients.
- **Derive variants collapse.** The derive resolves one crate name where it
  resolved the facade's and the Tokio package's.
- **A shorter release.** The order is `libtmux-macros`, `libtmux-core`,
  `libtmux`, `tmux-workspace` and `tmux-mcp`: two packages fewer to bump,
  package, publish and wait for on the index.
- The [staged consumer check][consumers] verifies that `cargo tree -e normal`
  contains no Tokio for the blocking-only profile. A dependency that enables
  `tokio` can add it to the same build graph.
- With both clients disabled, enabling `control-mode` still pulls in
  `tempfile` and enabling `tracing` pulls in `tracing` and their transitive
  dependencies. Cargo features add dependencies and provide no condition
  requiring both a client feature and a capability feature. Splitting
  either feature by driver would add choices for applications using both
  clients. Code that needs shared values and no driver can depend on
  `libtmux-core`.
- **The edit loop is unmeasured.** The merged crate's build and test time for
  a change to either driver had not been measured when this record was
  written.
- **Migration cost has no weight.** The workspace is an alpha, and the
  changelog marks the break.

## Open questions

- Audience preference between the root blocking `Server` and peer modules is
  unmeasured. Revisit the root if Tokio users repeatedly pick the blocking
  type.
- The performance of a worker shared between the drivers is unmeasured.

## Release criteria

1. Compile the rendered examples of each client in a consumer that enables
   only that client's feature. The gate must reject the E0432 case above.
2. Check the normal dependency graph of each feature profile, and require that
   `blocking` without `tokio` lists no `tokio`.
3. Require retired imports to fail, and document each replacement path in the
   breaking changelog.

[release]: https://github.com/libtmux/libtmux-rs/commit/244fc230
[unification]: https://doc.rust-lang.org/cargo/reference/features.html#feature-unification
[resolver]: https://doc.rust-lang.org/cargo/reference/resolver.html#features
[consumers]: https://github.com/libtmux/libtmux-rs/tree/master/scripts/check-package-contents
