# Tokio to native public API coverage

Declared coverage status: **DECLARED-COMPLETE**.

All-feature Tokio declarations covered: 706/706 (100%). Full declared coverage
also requires every recorded feature profile and associated type to pass.
Runtime behaviour equivalence is separate.

## Scope and counts

A record is an exported path, declaration, field, variant or trait
implementation. It is not a distinct operation. Shared Cargo types are defined
once in core; getters and builder setters are distinct calls, but do not each
represent a tmux command.

Coverage runs from Tokio to the native blocking driver. Native additions remain
visible and do not waive a Tokio obligation. The comparison ignores argument
labels and the runtime namespace, resolves shared Cargo aliases, and
automatically permits only async fn versus fn. Closure and iteration differences
need individual positive mappings.

| Inventory scope | Public records |
| --- | ---: |
| `libtmux-core` | 3272 |
| `libtmux` | 135 |
| `libtmux::blocking` | 787 |
| `libtmux::tokio` | 706 |

| Raw driver comparison | Records |
| --- | ---: |
| declaration-difference | 19 |
| matching | 407 |
| missing-blocking | 2 |
| missing-tokio | 83 |
| runtime-async-only | 278 |

Raw missing paths can represent different runtime interfaces or additional
native entry points. The reviewed comparison below retains every raw declaration
and status in the JSON; no namespace is exempted.

| Reviewed comparison | Records | Declared callable records |
| --- | ---: | ---: |
| matching | 407 | 146 |
| native-addition | 83 | 34 |
| runtime-async-only | 278 | 278 |
| verified-adapter | 21 | 19 |

## Object and workflow methods

Callable records exclude re-export-only function paths. Same-name calls can
still have different inputs, outputs or errors; those types are compared
separately. Shared Plan data and plan execution, snapshot data and object
accessors, and control notices and subscriptions each retain their own
obligations.

| Owner | Blocking calls | Tokio calls | Same names | Shared core calls |
| --- | ---: | ---: | ---: | ---: |
| `Server` | 142 | 130 | 130 | 0 |
| `Session` | 57 | 57 | 57 | 0 |
| `Window` | 60 | 60 | 60 | 0 |
| `Pane` | 79 | 79 | 79 | 0 |
| `Client` | 22 | 22 | 22 | 0 |
| `WindowLink` | 8 | 8 | 8 | 0 |
| `ServerBuilder` | 10 | 10 | 10 | 0 |
| `CaptureOptions` | 0 | 0 | 0 | 9 |
| `NewWindowOptions` | 0 | 0 | 0 | 12 |
| `SplitOptions` | 0 | 0 | 0 | 12 |
| `JoinOptions` | 0 | 0 | 0 | 3 |
| `control::ControlSender` | 17 | 11 | 11 | 0 |
| `control::ControlEvents` | 3 | 3 | 3 | 0 |
| `control::PaneOutput` | 6 | 5 | 5 | 0 |

Re-exported builders expose their defining core methods directly. Their zero
driver-local counts do not mean those methods are absent; the shared core column
counts that surface once.

## Grouped surface

| Group | Shared core | Facade | Uncovered Tokio | Native additions | Different declarations |
| --- | ---: | ---: | ---: | ---: | ---: |
| builders | 50 | 3 | 0 | 0 | 0 |
| configuration-and-lifecycle | 46 | 3 | 0 | 27 | 0 |
| control-and-streams | 288 | 4 | 0 | 43 | 0 |
| objects-and-accessors | 3 | 0 | 0 | 0 | 0 |
| output-and-errors | 510 | 17 | 0 | 3 | 0 |
| plans | 483 | 1 | 0 | 0 | 0 |
| query-and-schema | 349 | 5 | 0 | 0 | 0 |
| server-operations | 0 | 1 | 0 | 10 | 0 |
| shared-and-other-types | 1362 | 91 | 0 | 0 | 0 |
| snapshots-and-identities | 181 | 10 | 0 | 0 | 0 |
| test-support | 0 | 0 | 0 | 0 | 0 |

## Verified runtime adapters

### `closure-server-scoped`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-try-scoped`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-try-with-channel-lock`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-try-with-env`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-try-with-routed-control`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-try-with-session`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-try-with-temporary`

The Tokio callback returns a future. Both clients pass the same server handle
type for their driver and preserve the operation result and lifecycle error.

### `closure-server-with-channel-lock`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-with-env`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-with-routed-control`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-with-session`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-with-temporary`

The Tokio callback returns a future. Both clients pass the same server handle
type for their driver and propagate unified errors.

### `closure-session-try-with-program`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-session-try-with-window`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-session-with-program`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-session-with-window`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-test-retry-until`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-window-try-with-pane`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-window-with-pane`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `iteration-controlevents`

The synchronous Iterator replaces the asynchronous Stream for the same concrete
receiver. Compiled associated Item payloads and errors must match in every
captured feature profile.

### `iteration-paneoutput`

The synchronous Iterator replaces the asynchronous Stream for the same concrete
receiver. Compiled associated Item payloads and errors must match in every
captured feature profile.

## Compiled feature profiles

[Compact profile evidence](api-profiles.json) reconstructs each physical ledger
byte for byte and checks associated Item/Fields types extracted from rustdoc.
The checked scope is the recorded Linux named profiles below, including isolated
features and control with plan. It does not assert every unrecorded feature
combination or runtime behaviour.

| Profile | Tokio records | Blocking records | Uncovered | Associated type differences |
| --- | ---: | ---: | ---: | ---: |
| `all` | 706 | 787 | 0 | 0 |
| `control-mode` | 591 | 672 | 0 | 0 |
| `control-plan` | 613 | 694 | 0 | 0 |
| `default` | 575 | 614 | 0 | 0 |
| `derive` | 576 | 615 | 0 | 0 |
| `full` | 651 | 732 | 0 | 0 |
| `no-default` | 538 | 577 | 0 | 0 |
| `plan` | 559 | 598 | 0 | 0 |
| `query` | 575 | 614 | 0 | 0 |
| `schema` | 538 | 577 | 0 | 0 |
| `serde` | 538 | 577 | 0 | 0 |
| `test-support` | 592 | 631 | 0 | 0 |
| `tracing` | 538 | 577 | 0 | 0 |
| `unstable-fuzzing` | 628 | 709 | 0 | 0 |

## Feature routing and proof limits

Both clients are modules of one package, so one manifest entry routes each
feature to both. The compiled profiles above, not a comparison of two manifests,
show whether a feature gates the same declarations in each client.

| Feature | Enables |
| --- | --- |
| `default` | `blocking`, `query` |
| `blocking` | `dep:getrandom`, `dep:rustix`, `rustix/event` |
| `tokio` | `dep:futures-core`, `dep:getrandom`, `dep:rustix`, `dep:tokio` |
| `control-mode` | nothing |
| `derive` | `libtmux-core/derive`, `query` |
| `plan` | `libtmux-core/plan` |
| `query` | `libtmux-core/query` |
| `schema` | `dep:schemars`, `dep:serde_json`, `libtmux-core/schema`, `serde` |
| `serde` | `dep:serde`, `libtmux-core/serde` |
| `test-support` | nothing |
| `tracing` | `dep:tracing` |
| `unstable-fuzzing` | `libtmux-core/unstable-fuzzing`, `control-mode`, `query`, `serde` |
| `full` | `blocking`, `tokio`, `control-mode`, `derive`, `plan`, `query`, `schema`, `serde`, `tracing` |

No declaration, feature-profile or associated-type proof gap remains in this
captured scope. This is not a runtime behaviour verdict; lifecycle, byte,
receipt and cancellation contracts require their native tests.

## Verification

`just api-parity-inventory-check` verifies report freshness. It does not require
coverage. `just api-parity-check` requires complete Tokio-to-native declarations
and captured profile/type proof. CI rebuilds the public baselines and physical
profiles before checking the compact evidence and strict comparison.
