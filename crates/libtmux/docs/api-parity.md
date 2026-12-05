# Tokio to native public API coverage

Declared coverage status: **DECLARED-COMPLETE**.

All-feature Tokio declarations covered: 659/659 (100%). Full declared coverage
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

| Package | Public records |
| --- | ---: |
| `libtmux-core` | 2936 |
| `libtmux-blocking` | 730 |
| `libtmux-tokio` | 659 |
| `libtmux` | 78 |

| Raw driver comparison | Records |
| --- | ---: |
| declaration-difference | 6 |
| matching | 394 |
| missing-blocking | 2 |
| missing-tokio | 73 |
| runtime-async-only | 257 |

Raw missing paths can represent different runtime interfaces or additional
native entry points. The reviewed comparison below retains every raw declaration
and status in the JSON; no namespace is exempted.

| Reviewed comparison | Records | Declared callable records |
| --- | ---: | ---: |
| matching | 394 | 141 |
| native-addition | 73 | 29 |
| runtime-async-only | 257 | 257 |
| verified-adapter | 8 | 5 |

## Object and workflow methods

Callable records exclude re-export-only function paths. Same-name calls can
still have different inputs, outputs or errors; those types are compared
separately. Shared Plan data and plan execution, snapshot data and object
accessors, and control notices and subscriptions each retain their own
obligations.

| Owner | Blocking calls | Tokio calls | Same names | Shared core calls |
| --- | ---: | ---: | ---: | ---: |
| `Server` | 123 | 111 | 111 | 0 |
| `Session` | 50 | 50 | 50 | 0 |
| `Window` | 57 | 57 | 57 | 0 |
| `Pane` | 76 | 76 | 76 | 0 |
| `Client` | 22 | 22 | 22 | 0 |
| `WindowLink` | 7 | 7 | 7 | 0 |
| `ServerBuilder` | 10 | 10 | 10 | 0 |
| `CaptureOptions` | 0 | 0 | 0 | 9 |
| `NewWindowOptions` | 0 | 0 | 0 | 11 |
| `SplitOptions` | 0 | 0 | 0 | 11 |
| `JoinOptions` | 0 | 0 | 0 | 3 |
| `control::ControlSender` | 17 | 11 | 11 | 0 |
| `control::ControlEvents` | 3 | 3 | 3 | 0 |
| `control::PaneOutput` | 5 | 5 | 5 | 0 |

Re-exported builders expose their defining core methods directly. Their zero
driver-local counts do not mean those methods are absent; the shared core column
counts that surface once.

## Grouped surface

| Group | Shared core | Facade | Uncovered Tokio | Native additions | Different declarations |
| --- | ---: | ---: | ---: | ---: | ---: |
| builders | 49 | 1 | 0 | 0 | 0 |
| configuration-and-lifecycle | 30 | 0 | 0 | 27 | 0 |
| control-and-streams | 285 | 1 | 0 | 34 | 0 |
| objects-and-accessors | 3 | 0 | 0 | 0 | 0 |
| output-and-errors | 456 | 8 | 0 | 3 | 0 |
| plans | 482 | 1 | 0 | 0 | 0 |
| query-and-schema | 349 | 5 | 0 | 0 | 0 |
| server-operations | 0 | 0 | 0 | 9 | 0 |
| shared-and-other-types | 1102 | 52 | 0 | 0 | 0 |
| snapshots-and-identities | 180 | 10 | 0 | 0 | 0 |
| test-support | 0 | 0 | 0 | 0 | 0 |

## Verified runtime adapters

### `closure-server-with-channel-lock`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-with-session`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-session-with-window`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-test-retry-until`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-window-with-pane`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `filterable-derive-provider`

Both derive entry points call the shared expander with the Cargo package that
re-exports the macro. Packaged consumers verify both directions with renamed
dependencies.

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
| `all` | 659 | 730 | 0 | 0 |
| `control-mode` | 528 | 599 | 0 | 0 |
| `control-plan` | 550 | 621 | 0 | 0 |
| `default` | 514 | 552 | 0 | 0 |
| `derive` | 515 | 553 | 0 | 0 |
| `full` | 588 | 659 | 0 | 0 |
| `no-default` | 477 | 515 | 0 | 0 |
| `plan` | 498 | 536 | 0 | 0 |
| `query` | 514 | 552 | 0 | 0 |
| `schema` | 477 | 515 | 0 | 0 |
| `serde` | 477 | 515 | 0 | 0 |
| `test-support` | 547 | 585 | 0 | 0 |
| `tracing` | 477 | 515 | 0 | 0 |
| `unstable-fuzzing` | 565 | 636 | 0 | 0 |

## Feature routing and proof limits

| Feature | Comparison |
| --- | --- |
| `control-mode` | present-both |
| `default` | same-routing |
| `derive` | same-routing |
| `full` | same-routing |
| `plan` | same-routing |
| `query` | same-routing |
| `schema` | present-both |
| `serde` | present-both |
| `test-support` | present-both |
| `tracing` | same-routing |
| `unstable-fuzzing` | same-routing |

No declaration, feature-profile or associated-type proof gap remains in this
captured scope. This is not a runtime behaviour verdict; lifecycle, byte,
receipt and cancellation contracts require their native tests.

## Verification

`just api-parity-inventory-check` verifies report freshness. It does not require
coverage. `just api-parity-check` requires complete Tokio-to-native declarations
and captured profile/type proof. CI rebuilds the public baselines and physical
profiles before checking the compact evidence and strict comparison.
