# Blocking and Tokio public API parity

Declared parity status: **INCOMPLETE**.

This inventory checks every recorded public declaration. A current inventory
does not prove full API or runtime behaviour parity.

## Scope and counts

A record is an exported path, declaration, field, variant or trait
implementation. It is not a distinct operation. Re-exports can expose the same
Cargo type through different paths; getters and builder setters are distinct
calls, but do not each represent a tmux command.

| Package | Public records |
| --- | ---: |
| `libtmux-core` | 2146 |
| `libtmux-blocking` | 87 |
| `libtmux-tokio` | 1305 |
| `libtmux` | 65 |

| Raw driver comparison | Records |
| --- | ---: |
| declaration-difference | 14 |
| matching | 14 |
| missing-blocking | 1277 |
| missing-tokio | 59 |

The next table applies individual positive mappings for shared Cargo types,
runtime policy and native iteration adapters. Each row retains its raw status
and exact declarations in the JSON. No namespace is exempted.

| Reviewed comparison | Records | Declared callable records |
| --- | ---: | ---: |
| declaration-difference | 14 | 14 |
| matching | 14 | 1 |
| missing-blocking | 1217 | 481 |
| missing-tokio | 22 | 12 |
| runtime-specific | 44 | 11 |
| verified-adapter | 2 | 1 |
| verified-shared-core | 51 | 0 |

Callable records exclude re-export-only function paths. The following owner
groups help distinguish missing object workflows from path differences.
Same-name calls can still have different inputs, outputs or errors.

| Owner | Blocking calls | Tokio calls | Same names |
| --- | ---: | ---: | ---: |
| `Server` | 15 | 104 | 6 |
| `Session` | 0 | 50 | 0 |
| `Window` | 0 | 56 | 0 |
| `Pane` | 0 | 75 | 0 |
| `Client` | 0 | 22 | 0 |
| `WindowLink` | 0 | 7 | 0 |
| `ServerBuilder` | 0 | 10 | 0 |
| `CaptureOptions` | 0 | 9 | 0 |
| `NewWindowOptions` | 0 | 9 | 0 |
| `SplitOptions` | 0 | 8 | 0 |
| `JoinOptions` | 0 | 3 | 0 |
| `control::ControlSender` | 5 | 11 | 1 |
| `control::ControlEvents` | 2 | 3 | 2 |
| `control::PaneOutput` | 0 | 5 | 0 |

## Grouped surface

Shared core and facade records are included once in their defining inventories.
Driver gap columns below exclude verified common-root re-exports and runtime
mappings; they still count declarations rather than capabilities.

| Group | Shared core | Facade | Missing blocking | Missing Tokio | Different declarations |
| --- | ---: | ---: | ---: | ---: | ---: |
| builders | 22 | 1 | 64 | 0 | 0 |
| configuration-and-lifecycle | 0 | 0 | 32 | 3 | 0 |
| control-and-streams | 189 | 1 | 112 | 18 | 8 |
| objects-and-accessors | 0 | 0 | 251 | 0 | 0 |
| output-and-errors | 190 | 7 | 254 | 0 | 0 |
| plans | 436 | 1 | 67 | 0 | 0 |
| query-and-schema | 349 | 5 | 10 | 0 | 0 |
| server-operations | 0 | 0 | 97 | 1 | 6 |
| shared-and-other-types | 780 | 40 | 270 | 0 | 0 |
| snapshots-and-identities | 180 | 10 | 0 | 0 | 0 |
| test-support | 0 | 0 | 60 | 0 | 0 |

For example, core Plan declarations are available through the common facade,
while blocking Server::run_plan is absent. A shared Plan type does not supply
plan execution. The same distinction applies to snapshot types versus live
object methods, and to ControlNotice versus subscriptions or per-pane output
iteration.

## Feature gates and proof limits

Minimal per-item feature profiles are not recorded; all-features presence does
not prove feature parity.

Trait implementation associated Item types are omitted by the public ledger;
stream/iterator item equivalence is not proved.

Exact Cargo feature definitions, forwarding and source cfg directive
fingerprints are in [the JSON inventory](api-parity.json). Source directives
detect feature changes; they are not a compiled minimal-feature matrix.

| Feature | Comparison |
| --- | --- |
| `control-mode` | present-both |
| `default` | different-default-profile |
| `derive` | missing-blocking |
| `full` | missing-blocking |
| `plan` | missing-blocking |
| `query` | missing-blocking |
| `schema` | missing-blocking |
| `serde` | missing-blocking |
| `test-support` | missing-blocking |
| `tracing` | missing-blocking |
| `unstable-fuzzing` | missing-blocking |

Only async fn versus fn with otherwise equal normalised declarations is
automatic; no missing domain API is waived.

The ControlEvents iterator mapping verifies the shared notice payload and
synchronous receive adapter. It does not equate native error hierarchies or
shutdown ownership: those declarations remain visible separately. Tokio
scheduling and blocking timeout/cancellation types are mapped individually, with
source evidence.

## Missing blocking callable paths

These are declared Tokio calls without a blocking counterpart after the positive
mappings. This includes accessors and builder methods; the count is not a count
of native commands.

### `AccessRule` (3)

`mode`, `name`, `principal`.

### `CaptureOptions` (9)

`end`, `escape_sequences`, `history`, `join_wrapped`, `pending_escape`, `start`,
`trailing_spaces`, `trim_blank_cells`, `visible`.

### `Client` (22)

`attached_pane`, `attached_session`, `attached_window`, `created`, `detach`,
`get`, `height`, `is_control_mode`, `is_own`, `is_readonly`, `lock`, `name`,
`pid`, `redraw`, `refresh`, `refreshed`, `snapshot`, `suspend`, `switch_to`,
`term_name`, `tty`, `width`.

### `CommandResult` (13)

`command`, `exit_code`, `into_streams`, `refusal_for`, `request_id`, `signal`,
`stderr`, `stderr_lossy`, `stderr_utf8`, `stdout`, `stdout_lossy`,
`stdout_utf8`, `success`.

### `ControlClientLimits` (3)

`acquire_timeout`, `clients`, `max_clients`.

### `ControlLimits` (9)

`block_bytes`, `drain_timeout`, `line_bytes`, `max_block_bytes`,
`max_event_bytes`, `max_events`, `max_line_bytes`, `max_pending_requests`,
`max_reply_blocks`.

### `DispatchLimits` (5)

`acquire_timeout`, `in_flight`, `max_in_flight`, `max_parked`, `parked`.

### `EngineCapabilities` (1)

`tmux_version`.

### `Error` (11)

`after_cleanup`, `after_creation`, `after_effect`, `creation_receipt`,
`found_version`, `invalid_version_output_len`, `is_object_gone`, `is_transient`,
`kind`, `minimum_version`, `operation_effect`.

### `JoinOptions` (3)

`full`, `new`, `size`.

### `KeyBinding` (5)

`command`, `key`, `note`, `repeats`, `table`.

### `Layout` (2)

`as_str`, `minimum_release`.

### `ListingDecodeError` (2)

`field_name`, `row`.

### `MenuItem` (4)

`command`, `key`, `label`, `new`.

### `NewWindowOptions` (9)

`command`, `environment`, `index`, `new`, `placement`, `replace_existing`,
`select`, `start_directory`, `unnamed`.

### `OutputLimits` (4)

`max_stderr_bytes`, `max_stdout_bytes`, `stderr_bytes`, `stdout_bytes`.

### `Pane` (75)

`append_option`, `break_out`, `capture`, `capture_lines`, `capture_with`,
`clear_history`, `clock_mode`, `cmd`, `copy_mode`, `current_command`,
`current_path`, `display`, `exit_mode`, `format`, `from_env`, `from_env_value`,
`get`, `height`, `hook`, `id`, `index`, `is_active`, `is_at_bottom`,
`is_at_left`, `is_at_right`, `is_at_top`, `is_dead`, `is_in_mode`,
`is_input_disabled`, `is_piped`, `is_synchronized`, `join_into`, `key`, `kill`,
`left`, `option_names`, `options`, `paste_buffer`, `pid`, `pipe`, `refresh`,
`refreshed`, `resize`, `resize_by`, `respawn`, `select`, `send_key_names`,
`send_keys`, `send_line`, `send_prefix`, `session`, `session_id`, `set_hook`,
`set_option`, `set_title`, `set_typed_option`, `snapshot`, `split`,
`stream_output`, `stream_output_with_limits`, `swap_with`, `title`,
`toggle_zoom`, `top`, `tty`, `typed_option`, `unset_hook`, `unset_option`,
`wait_for_quiet`, `wait_for_text`, `wait_until`, `width`, `window`, `window_id`,
`window_index`.

### `ScopeError` (3)

`into_operation`, `into_value`, `tmux_error`.

### `Server` (98)

`access_rules`, `append_array_option`, `array_option`, `attached_sessions`,
`bind_key`, `buffer`, `buffer_names`, `builder`, `capabilities`, `chain`,
`check_alive`, `choose`, `clear_prompt_history`, `client`, `clients`, `cmd`,
`colors`, `command_prompt`, `config_file`, `daemon_version`, `default_timeout`,
`delete_buffer`, `display_menu`, `display_panes`, `display_popup`,
`environment`, `environment_all`, `find_window`, `format`, `from_env`,
`from_env_value`, `grant_access`, `has_session`, `hide_environment`,
`hierarchy`, `hook`, `hooks`, `identity`, `inspect_session`, `is_alive`,
`key_bindings`, `kill`, `load_buffer`, `lock_all`, `lock_channel`, `new`,
`option_names`, `options`, `over_control_mode`, `owns_control_client`,
`pane_by_id`, `panes`, `prompt_history`, `require_generation`,
`resolved_tmux_executable`, `revoke_access`, `run_plan`, `run_shell`,
`save_buffer`, `session`, `session_by_id`, `sessions`, `set_array_option`,
`set_buffer`, `set_environment`, `set_global_option`,
`set_global_window_option`, `set_hook`, `set_hooks`, `set_option`,
`set_typed_global_option`, `set_typed_global_window_option`, `set_typed_option`,
`shutdown`, `signal_channel`, `socket_name`, `socket_path`, `source_file`,
`spawn_shell`, `start`, `tmux_executable`, `typed_global_option`,
`typed_global_window_option`, `typed_key_bindings`, `typed_option`,
`unbind_key`, `unlock_channel`, `unset_array_option`, `unset_environment`,
`unset_hook`, `unset_option`, `validate_layouts`, `wait_for_channel`,
`window_by_id`, `window_links`, `windows`, `with_channel_lock`, `with_session`.

### `ServerBuilder` (10)

`build`, `colors`, `config_file`, `control_client_limits`, `default_timeout`,
`dispatch_limits`, `output_limits`, `socket_name`, `socket_path`,
`tmux_executable`.

### `Session` (50)

`active_window`, `append_option`, `attached_client_count`, `cmd`, `created`,
`detach_clients`, `display`, `environment`, `environment_all`, `format`,
`from_env`, `from_env_value`, `get`, `hide_environment`, `hook`, `hooks`, `id`,
`is_attached`, `key`, `kill`, `last_attached`, `last_window`, `lock`, `name`,
`new_window`, `next_window`, `option_names`, `options`, `panes`, `path`,
`previous_window`, `refresh`, `refreshed`, `rename`, `search_windows`,
`set_environment`, `set_hook`, `set_hooks`, `set_option`, `set_typed_option`,
`snapshot`, `typed_option`, `unset_environment`, `unset_hook`, `unset_option`,
`window`, `window_at`, `window_count`, `windows`, `with_window`.

### `SparseValues` (8)

`first`, `get`, `indices`, `into_values`, `is_empty`, `iter`, `len`, `values`.

### `SplitOptions` (8)

`command`, `environment`, `full`, `new`, `select`, `size`, `start_directory`,
`zoom`.

### `Window` (56)

`active_pane`, `append_option`, `cmd`, `display`, `focus_direction`, `format`,
`from_env`, `from_env_value`, `get`, `has_activity`, `has_bell`, `height`,
`hook`, `id`, `index`, `is_active`, `is_linked`, `is_zoomed`, `key`, `kill`,
`last_activity`, `last_pane`, `layout`, `link`, `link_to`, `linked_sessions`,
`name`, `next_layout`, `option_names`, `options`, `pane_at`, `pane_count`,
`panes`, `previous_layout`, `refresh`, `refreshed`, `rename`, `resize`,
`resize_by`, `respawn`, `rotate`, `search_panes`, `select_layout`, `session`,
`session_id`, `set_hook`, `set_hooks`, `set_option`, `set_typed_option`,
`snapshot`, `split`, `typed_option`, `unset_hook`, `unset_option`, `width`,
`with_pane`.

### `WindowLink` (7)

`into_window`, `move_to`, `select`, `snapshot`, `swap_with`, `unlink`, `window`.

### `control::BlockResult` (6)

`blocks`, `hook_failures`, `number`, `output`, `refusal_for`, `succeeded`.

### `control::ControlMode` (1)

`reply_timeout`.

### `control::ControlSender` (10)

`is_closed`, `mute_pane`, `pause_after`, `reply_timeout`, `resume_pane`,
`run_plan`, `subscribe`, `unmute_pane`, `unsubscribe`, `watch_only`.

### `control::PaneOutput` (5)

`next_chunk`, `pane`, `sender`, `shutdown`, `snapshot`.

### `plan::OperationReport` (5)

`attribution`, `index`, `kind`, `outcome`, `value`.

### `plan::Outcome` (1)

`is_complete`.

### `plan::PlanResult` (5)

`created`, `dispatches`, `is_complete`, `operations`, `steps`.

### `plan::StepOutcome` (7)

`attribution`, `has_sensitive_input`, `outcomes`, `refusal`, `stderr`, `stdout`,
`step`.

### `test` (4)

`install_executable`, `reap_abandoned_servers`, `scaled`, `unique_name`.

### `test::DaemonState` (1)

`is_running`.

### `test::TestServer` (8)

`builder`, `daemon_pid`, `daemon_state`, `new`, `server`, `session`, `shutdown`,
`socket_path`.

### `test::TestServerBuilder` (6)

`control_client_limits`, `dispatch_limits`, `lifecycle_timeout`,
`output_limits`, `start`, `tmux_executable`.

### `test::TestServerError` (2)

`kind`, `stage`.

## Verification

`just api-parity-inventory-check` verifies exact grouping, input fingerprints
and current reports. It explicitly reports incomplete parity.

`just api-parity-check` additionally requires complete declarations, feature
routing and profile/type proof. It fails while any gap remains. CI runs the
strict check after checking the public API baselines against rustdoc.
