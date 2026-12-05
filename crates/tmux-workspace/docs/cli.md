# `tmux-workspace` command reference

The [README](https://crates.io/crates/tmux-workspace) shows the commands. This page is the detail behind
them: how a workspace is found, what a load does when it cannot finish, what
machine output promises, and where the command departs from tmuxp. Every
switch is in `tmux-workspace <command> --help` and in the manual page:

```console
$ tmux-workspace --generate man > ~/.local/share/man/man1/tmux-workspace.1
```

## Finding a workspace

`load`, `convert` and `edit` take a WORKSPACE, which is one of:

- a file: `./dev.yaml`, `dev.yml`, `dev.json`;
- a project directory holding `.tmuxp.yaml`, `.tmuxp.yml` or `.tmuxp.json`,
  written as a path: `.`, `./api` or `api/`;
- a bare name, `dev`, looked up only in the first of these directories that
  exists: `$TMUXP_CONFIGDIR`, `$XDG_CONFIG_HOME/tmuxp` (else
  `~/.config/tmuxp`), and `~/.tmuxp`.

A bare name is never looked for in the current directory, as in tmuxp, so a
`dev.yaml` that happens to be there cannot stand in for the configured one.
Write `./dev` to mean the local file; when only a local one exists, the error
says so.

`ls` lists the project files from the current directory up to your home
directory, then the files in that workspace directory. `--tree` groups them
by directory. In the human tree, `--full` shows windows and the first command
in each pane. Use `--full` without `--tree` to display the authored document, or
with `--json` to read that document from the `config` field. Human labels and
paths escape control characters. JSON and NDJSON keep the original values.

`search` matches regular expressions against those same files. A term written
`FIELD:PATTERN` is limited to one field -- `name`, `session` (`s`), `path`
(`p`), `window` (`w`) or `pane` -- and terms combine with AND unless `--any`
is given. The `pane` field searches each authored command string, including
`cmd` in a command mapping.

```console
$ tmux-workspace search session:api window:logs
```

## Choosing the tmux server

The command finds `tmux` through `PATH`. An attached load reuses that executable
for its final attach or client switch.

`load` and `freeze` use the first of these that names a socket:

1. `-S`, a socket path, or `-L`, a socket name.
2. `LIBTMUX_SOCKET_PATH`, a socket path, as `-S`.
3. `LIBTMUX_SOCKET`, a socket name, as `-L`.
4. None. tmux gets neither flag and picks the server itself: the one `TMUX`
   names when the command runs inside tmux, and its default socket otherwise.

`-S` and `-L` leave both variables unread. `LIBTMUX_SOCKET_PATH` wins when
both are set, and a variable that is empty or only whitespace counts as unset.
Without `-S`, `-L` or either variable, a `TMUX` that is not
`socket,pid,session` stops the command with exit status 2. A flag or a
variable names the server, so a `TMUX` beside it is not read.
`shell` passes `-S` and `-L` on to tmuxp, which reads neither variable and
uses the `TMUX` socket inside tmux.

## Loading

`load` builds each WORKSPACE in order, then attaches to the last one, or
switches to it when run inside tmux. `-d` builds without attaching and `-s`
names the last session. `-a` adds the windows to the session of the pane
`load` runs in instead of creating one, and moves the client only to a window
that sets `focus: true`. All inputs go to that session. `--append` returns
a usage error outside tmux. `-d` takes precedence over `-a` and builds each
input as a separate detached session.

`--dry-run` prints what `load` would build, read from the same normalized
workspace it builds from: each session, window, layout, pane directory and
command, and each environment variable by name only, since a pane's can hold
the loader's own values. It asks tmux nothing and runs no `before_script`;
under `--json` it is one document with `"status": "dry_run"`:

```console
$ tmux-workspace --json load --dry-run dev
```

With stdin a terminal and no `-y`, `load` asks before it switches or attaches.
Inside tmux, for a session the document would create, it asks
`Already inside tmux: switch (y), load detached (n), or append (a)?`; for a
session that already exists it asks `<name> is already running. Attach?`.
Without a terminal, under `--json` or `--ndjson`, or with `-y`, it proceeds
without asking.

Run from inside tmux, `load` checks that `TMUX` names the daemon on the target
socket, that `TMUX_PANE` is a pane there, and that a client is attached to
that pane's session, and refuses with exit status 2 before building anything
if one does not hold. Aimed at a different tmux server, it refuses the same
way and names `-d`.

A new session is sized from `TMUXP_DEFAULT_COLUMNS` and `TMUXP_DEFAULT_ROWS`
(else `COLUMNS`/`ROWS`, else 80x24); the invoking terminal overrides that
when stdout is one, and `COLUMNS`/`LINES` override the terminal.
`TMUXP_DETECT_TERMINAL_SIZE` set to anything but `1` passes no size at all.

A load that cannot finish removes what it created -- the session, the windows
it built, the bootstrap window -- and reports `error`. A load that reuses a
session missing something the document asks for reports `session_mismatch`.
An append that fails names the windows it kept.

## Documents

`tmux-workspace` reads the documents tmuxp reads, with these rules:

- A key starting with `x-`, at any level, is inert: accepted, ignored at load,
  and preserved by `convert`. Every other unknown key is refused, and the
  refusal names the `x-` prefix.
- `<<: *anchor` and `<<: [*a, *b]` merge keys resolve at every level, and
  explicit keys override merged ones.
- Leave out `windows` or write `windows: null` to open one blank window.
  A null entry in a window list opens a blank window in that position.
  Omitted, null and empty `panes` give that window one pane. The pane
  inherits its directory, history setting and startup commands.
- `shell_command` and `shell_command_before` accept a single string,
  a command mapping or a list. A pane can also put `cmd` beside its options.
  In that form `enter`, `sleep_before` and `sleep_after` belong to the command.
  Use either `cmd` or `shell_command` on a pane.
- `global_options` applies through tmux's global session table
  (`set-option -g`). An option tmux keeps only per window, such as
  `pane-base-index`, is applied to every window when listed under the
  session's `options:`.
- A window that names no `layout` is tiled. tmuxp stacks it instead.
- With no `focus`, the last pane a window builds stays active, as in tmuxp.
- `session_name` may not contain `:` or `.`, which tmux reads as window and
  pane separators in a target.
- `config` and `socket_name` in a document are refused; use `-f`, `-L` or
  `-S`.
- `~` and `$NAME` expand from the loader's environment in names, start
  directories, options, environment values and `before_script`. In a command
  or a `shell` they are left for the pane's shell, and the loader's value of
  each variable named is added to that pane's environment unless the document
  sets it. tmuxp pastes the value into the command instead, so a value
  holding `;` or `$(...)` runs as a command of its own; here it stays data.
  Two consequences: `'$NAME'` in single quotes stays literal, and `$PWD` is
  the pane's directory, which the shell sets itself.

### Pane readiness

`workspace_builder_options` accepts only `pane_readiness`; an unknown field is
a warning and the document still loads. `auto`, the default, and `always` or
`true` enable a readiness probe for panes using the default shell. A pane's
explicit `shell`, including an inherited `window_shell`, skips the probe.
`never` or `false` disables it. The probe observes the cursor moving from
`0,0`, not a verified shell prompt or application-ready state. If the probe
cannot read the cursor or reaches its two-second budget, it emits a warning
and continues typing commands.

## Bootstrap scripts

`before_script` runs before the session is built. It is split into an
executable and arguments with shell-style quoting and no expansion. An
executable starting with `.` resolves from the workspace file's directory;
absolute paths and commands found through `PATH` keep their meaning. It runs
in the session's `start_directory` when set, else the current directory.

A missing, non-executable or failing script fails the load with code
`script_failed`, exit status 1, and removes the session `load` created for it,
never a borrowed or appended one.

Output collects up to 1 MiB per stream. A human load gives the script the
terminal's stdin and foreground process group, and restores both on exit,
failure or cancellation. Ctrl-Z suspends the whole job; resume it with `fg`.
Machine loads close the script's stdin.

Scripted loads need a safe, non-reaping child observer. On Unix targets whose
bindings lack one -- Cygwin, NetBSD and OpenBSD among them -- scripted and
Python-extension loads fail before touching tmux; other commands work.

## Python extensions

`plugins` and `workspace_builder` run through a bridge to tmuxp. A nonempty
plugin list or builder string needs a Python environment with:

- tmuxp 1.74.x.
- A Python libtmux that declares tmux 3.3a or newer as a hard minimum, with a
  per-command daemon version check.
- `libtmux.common.TMUX_OPTIONAL_FEATURE_POLICY_VERSION >= 2`.

Select the environment through `TMUX_WORKSPACE_PYTHON` or `PATH`. Both
requirements are checked before tmuxp imports. An absent or empty plugin or
builder value keeps the native builder. The bridge's request travels in an
environment variable, not the child's command line, and `shell` also runs
tmuxp's Python shell.

A custom `workspace_builder` receives an omitted `windows` key as authored
and can supply its own windows. For pane commands consumed by the pinned
Python bridge, use a list under `shell_command` or `shell_command_before`.
The Python shell requires a running daemon and an existing session. Create
the session with `load -d` before opening it. `shell --yes` returns a usage
error.

The backend depends on two Python libtmux changes that are not released: the
[tmux-support change](https://github.com/tmux-python/libtmux/pull/779) and the
[optional-feature policy](https://github.com/tmux-python/libtmux/pull/780).
Released tmuxp 1.74.0 pins libtmux below 0.62, so installing it alone does not
qualify the bridge. Use a tmuxp environment carrying the updated library.

## Imports

`import tmuxinator` and `import teamocil` convert a project into a workspace
and validate it before printing or saving. A SOURCE is a file, or a bare name
found only in `$TMUXINATOR_CONFIG` (else `~/.tmuxinator`) or `~/.teamocil`.
Without `--save-to`, a human import asks, then saves `<name>.yaml` in the
workspace directory, creating it, so `load <name>` finds it next. Under
`--json` it prints the document instead.

tmuxinator imports keep ordered windows and panes, directories, layouts and
command arrays. `pre_window` lists keep their `; ` grouping and per-window
`pre` lists their `&&` grouping. Project lifecycle hooks, endpoint settings,
named panes and early synchronization are refused, and so is unexpanded ERB:
tmuxinator expands `<%= %>` through Ruby first, and no native reader does.

teamocil imports keep the session name (else the file's stem), windows,
directories, layouts, options, pane commands and focus. Legacy filters,
`clear`, pane widths and active `synchronize-panes` are refused; `<%` is
ordinary text.

The imported root is absolute, anchored to where the import ran. Import does
not need tmux or Python.

## Machine output

`--json` writes one JSON document to stdout; `--ndjson` streams one event per
line and takes precedence. Machine output never contains ANSI escapes, and a
load under either needs `-d` unless it appends. Every record carries
`schema_version`. A failure writes
`{"schema_version":1,"code":"...","message":"..."}` to stderr.
NDJSON events already written to stdout remain available after a failure;
nonempty stdout does not imply success:

| Exit | `code` | Meaning |
| --- | --- | --- |
| 0 | | Finished |
| 1 | `invalid_workspace`, `unsupported_key` | The document is malformed or asks for something refused |
| 1 | `workspace_not_found`, `session_not_found` | Nothing by that name |
| 1 | `session_mismatch`, `destination_exists` | Something already there does not match, or would be replaced |
| 1 | `tmux_failed`, `tmux_unavailable` | tmux refused, or is not running or installed |
| 1 | `tmux_unsupported` | tmux is older than the minimum, or names no release |
| 1 | `script_failed` | `before_script` failed |
| 2 | `usage` | The invocation itself is wrong; nothing ran |
| 130 | `interrupted` | `SIGINT` or `SIGTERM` |

`load --ndjson` emits `session-created`, `window-created`, `pane-created`,
`window-completed`, `pane-completed`, `script-started`, `script-output` and
`script-completed`. An interrupted load reports the inputs it completed and
the session, window and pane IDs tmux acknowledged; it does not roll them
back, and after a mutation has begun `outcome_unknown: true` warns that more
may have applied. A script that builds sessions reads the events as they
happen:

```console
$ tmux-workspace --ndjson load -d api web
```

## Logging

`load --log-file PATH` appends JSON records to a regular file, created
owner-only; symlinks and other invalid destinations are refused before tmux
runs. `--log-level info` adds load events and `debug` adds child output, up
to 1 MiB per stream. The default is `warning`, and the level never changes an
exit status.

```console
$ tmux-workspace load -d --log-file load.log --log-level debug dev
```

## Generating completions and the manual

`--generate` writes `bash`, `zsh`, `fish`, `powershell`, `elvish`, `man` or
`schema` without needing tmux or Python:

```console
$ tmux-workspace --generate zsh > ~/.zfunc/_tmux-workspace
```

```console
$ tmux-workspace --generate bash > ~/.local/share/bash-completion/completions/tmux-workspace
```

```console
$ tmux-workspace --generate fish > ~/.config/fish/completions/tmux-workspace.fish
```

`schema` exports the command graph: positional arity, aliases, groups,
conflicts, overrides and numeric bounds. Under `--json` or `--ndjson` the
artifact's exact bytes arrive in `artifact.content`.

## Where the command and the library differ

The package ships the command and a library with separate builders, and both
read a document the way tmuxp does: merge keys, `window_shell` for every pane,
a pane's `environment` replacing its window's, and a blank window when
`windows` is omitted. Both also leave `$NAME` in a command to the pane's
shell, with the loader's value in the pane's environment.

| | Library | `tmux-workspace` command |
| --- | --- | --- |
| An unknown key | recorded in `unsupported_keys`; `Workspace::from_yaml_strict` refuses it unless it starts with `x-` | refused, unless it starts with `x-` |
| An empty `windows` list | keeps the window tmux made, as tmuxp does | refused |
| `before_script`, `plugins`, `options_after`, `workspace_builder_options` | not modelled | modelled |
| Omitted `windows` with a `workspace_builder` | builds a blank window | leaves window creation to the custom Python builder |
