# Tokio to native public API coverage

Declared coverage status: **DECLARED-COMPLETE**.

All-feature Tokio declarations covered: 677/677 (100%). Full declared coverage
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
| `libtmux-core` | 3056 |
| `libtmux-blocking` | 748 |
| `libtmux-tokio` | 677 |
| `libtmux` | 86 |

| Raw driver comparison | Records |
| --- | ---: |
| declaration-difference | 7 |
| matching | 404 |
| missing-blocking | 2 |
| missing-tokio | 73 |
| runtime-async-only | 264 |

Raw missing paths can represent different runtime interfaces or additional
native entry points. The reviewed comparison below retains every raw declaration
and status in the JSON; no namespace is exempted.

| Reviewed comparison | Records | Declared callable records |
| --- | ---: | ---: |
| matching | 404 | 142 |
| native-addition | 73 | 29 |
| runtime-async-only | 264 | 264 |
| verified-adapter | 9 | 6 |

## Object and workflow methods

Callable records exclude re-export-only function paths. Same-name calls can
still have different inputs, outputs or errors; those types are compared
separately. Shared Plan data and plan execution, snapshot data and object
accessors, and control notices and subscriptions each retain their own
obligations.

| Owner | Blocking calls | Tokio calls | Same names | Shared core calls |
| --- | ---: | ---: | ---: | ---: |
| `Server` | 126 | 114 | 114 | 0 |
| `Session` | 51 | 51 | 51 | 0 |
| `Window` | 59 | 59 | 59 | 0 |
| `Pane` | 77 | 77 | 77 | 0 |
| `Client` | 22 | 22 | 22 | 0 |
| `WindowLink` | 8 | 8 | 8 | 0 |
| `ServerBuilder` | 10 | 10 | 10 | 0 |
| `CaptureOptions` | 0 | 0 | 0 | 9 |
| `NewWindowOptions` | 0 | 0 | 0 | 12 |
| `SplitOptions` | 0 | 0 | 0 | 12 |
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
| builders | 50 | 1 | 0 | 0 | 0 |
| configuration-and-lifecycle | 30 | 0 | 0 | 27 | 0 |
| control-and-streams | 285 | 1 | 0 | 34 | 0 |
| objects-and-accessors | 3 | 0 | 0 | 0 | 0 |
| output-and-errors | 468 | 8 | 0 | 3 | 0 |
| plans | 484 | 1 | 0 | 0 | 0 |
| query-and-schema | 349 | 5 | 0 | 0 | 0 |
| server-operations | 0 | 0 | 0 | 9 | 0 |
| shared-and-other-types | 1207 | 60 | 0 | 0 | 0 |
| snapshots-and-identities | 180 | 10 | 0 | 0 | 0 |
| test-support | 0 | 0 | 0 | 0 | 0 |

## Verified runtime adapters

### `closure-server-with-channel-lock`

The native closure completes synchronously; after replacing only async
call/closure traits, all inputs, outputs, bounds and error types are identical.

### `closure-server-with-routed-control`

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
| `all` | 677 | 748 | 0 | 0 |
| `control-mode` | 545 | 616 | 0 | 0 |
| `control-plan` | 567 | 638 | 0 | 0 |
| `default` | 530 | 568 | 0 | 0 |
| `derive` | 531 | 569 | 0 | 0 |
| `full` | 605 | 676 | 0 | 0 |
| `no-default` | 493 | 531 | 0 | 0 |
| `plan` | 514 | 552 | 0 | 0 |
| `query` | 530 | 568 | 0 | 0 |
| `schema` | 493 | 531 | 0 | 0 |
| `serde` | 493 | 531 | 0 | 0 |
| `test-support` | 564 | 602 | 0 | 0 |
| `tracing` | 493 | 531 | 0 | 0 |
| `unstable-fuzzing` | 582 | 653 | 0 | 0 |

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
