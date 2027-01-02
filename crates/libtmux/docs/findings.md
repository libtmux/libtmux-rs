# Findings

What tmux, the platforms and this crate's own gates were found to do, and what
the crate does about each. The [design notes](design.md) explain why the crate
is shaped the way it is.

## Contents

- [Five option-refusal messages map to three error kinds](#five-option-refusal-messages-map-to-three-error-kinds)
- [tmux merges the server and session environments only when it starts a process](#tmux-merges-the-server-and-session-environments-only-when-it-starts-a-process)
- [tmux 3.3 through 3.4 send `run-shell` output to a pane](#tmux-33-through-34-send-run-shell-output-to-a-pane)
- [A `run-shell` command can end tmux 3.5 through 3.7c](#a-run-shell-command-can-end-tmux-35-through-37c)
- [Delayed pane exit reports](#delayed-pane-exit-reports)
- [An owned program starts behind a placeholder](#an-owned-program-starts-behind-a-placeholder)
- [Muting a control-mode pane kills the server before tmux 3.7](#muting-a-control-mode-pane-kills-the-server-before-tmux-37)
- [A live pane can leave a control connection's output coverage](#a-live-pane-can-leave-a-control-connections-output-coverage)
- [Asking for the clipboard can kill tmux before 3.6a](#asking-for-the-clipboard-can-kill-tmux-before-36a)
- [A one-binding key listing goes to the message log on tmux 3.7 through 3.7c](#a-one-binding-key-listing-goes-to-the-message-log-on-tmux-37-through-37c)
- [Older tmux releases retain disconnected `wait-for` clients](#older-tmux-releases-retain-disconnected-wait-for-clients)
- [Poll loops and deadlines that made tests flaky under load](#poll-loops-and-deadlines-that-made-tests-flaky-under-load)
- [How a fixture process idles without burning a core](#how-a-fixture-process-idles-without-burning-a-core)
- [`Client` reads its attached session, window and pane by id](#client-reads-its-attached-session-window-and-pane-by-id)
- [A session named with `:` or `.` needs a trailing `:` to be targeted](#a-session-named-with--or--needs-a-trailing--to-be-targeted)
- [`list-clients` can omit suspended, locked and exiting clients](#list-clients-can-omit-suspended-locked-and-exiting-clients)
- [`display-message` falls back to the current pane when `-t` does not resolve](#display-message-falls-back-to-the-current-pane-when--t-does-not-resolve)
- [A socket path does not identify a tmux server](#a-socket-path-does-not-identify-a-tmux-server)
- [Limits on tmux output and concurrent dispatches](#limits-on-tmux-output-and-concurrent-dispatches)
- [Control-mode limits and reply deadlines](#control-mode-limits-and-reply-deadlines)
- [Which tmux releases the lanes build](#which-tmux-releases-the-lanes-build)
- [Native buffer, `break-pane` and `split-window -p` defects](#native-buffer-break-pane-and-split-window--p-defects)
- [tmux 3.3a frees an uninitialized layout error cause](#tmux-33a-frees-an-uninitialized-layout-error-cause)
- [Replacing the socket between preflight and `-C`](#replacing-the-socket-between-preflight-and--c)
- [The macOS lane and what it found](#the-macos-lane-and-what-it-found)
- [On macOS a pane accepts about a kilobyte of input at once](#on-macos-a-pane-accepts-about-a-kilobyte-of-input-at-once)
- [Listing methods return `Result` under the short name](#listing-methods-return-result-under-the-short-name)
- [Fuzz targets for the parsers that read external bytes](#fuzz-targets-for-the-parsers-that-read-external-bytes)
- [`public-api.txt` records the public surface](#public-apitxt-records-the-public-surface)
- [`tmux-mcp` limits its own dispatches and output](#tmux-mcp-limits-its-own-dispatches-and-output)
- [Example coverage is counted per crate-root type](#example-coverage-is-counted-per-crate-root-type)
- [Waiting on a channel or a pane](#waiting-on-a-channel-or-a-pane)
- [Why pane waits poll the scrollback](#why-pane-waits-poll-the-scrollback)
- [A just-forked pane is named `tmux` by `automatic-rename`](#a-just-forked-pane-is-named-tmux-by-automatic-rename)

## Five option-refusal messages map to three error kinds

tmux exits 1 for every way an option can be refused, so the classification
reads stderr. It carries one of five strings, and they reduce to three
`OptionErrorKind`s: `invalid option` and `unknown option` both mean no option
goes by that name (`Unknown`), `ambiguous option` means the name is a prefix of
several (`Ambiguous`), and `bad value` (a flag) and `value is invalid` (a
number) both mean the option will not hold the value (`BadValue`). Python
libtmux's `handle_option_error` matches the first three strings and raises one
of four exceptions.

Python raises a separate `UnknownOption` for `unknown option`. In the sources of
3.2a, 3.4, 3.5a, 3.6 and 3.7b that branch is unreachable: `cmd-set-option.c`
and `cmd-show-options.c` both call `options_match` first, which either fails
with `invalid option`/`ambiguous option` or returns the canonical table name.
Only then do they call `options_scope_from_name`, whose own table walk is where
`unknown option` lives, and by then the name has already matched the table.
The crate still matches `unknown option` and maps it to `Unknown`, because the
two strings mean the same thing and tmux is free to reorder the calls.

`real_tmux_compat_error_option_refusal_wording_is_recognized` pins all of it
against whichever tmux the lane runs.

## tmux merges the server and session environments only when it starts a process

tmux keeps the server environment and each session's environment as separate
stores for the session's whole life. It does not copy the server's into a new
session, and does not layer one over the other when either is read. It merges
them only when it starts a process.

From outside, that looks like this:

- `show-environment -t <session> NAME` reports `unknown variable` for a name
  set with `set-environment -g`, whether the session was created before or
  after the global entry existed. A session read does not fall back to the
  server's store.
- A pane started in that session is nonetheless handed the value.
- Where both stores hold a name, the process gets the session's.
- A name marked with `-r` is absent from the process's environment, not empty.
  `EnvironmentEntry::Removed` is its own state for that reason: a name missing
  from the store is `None`, and a name the store marks removed is `Removed`,
  which the merge turns into absence.

The two accessors report what each store holds, and neither predicts what a
pane will be handed.
`a_started_process_gets_the_server_and_session_environments_merged` pins the
merge by reading the variables back out of a running process, the only place
the merge can be seen.

`Server` and `Session` share `internal::environment`, parameterised by a
`Scope` that is either `-g` or `-t <target>`, so both parse the listing the
same way. A value containing a newline occupies more than one line of
`show-environment`, and a continuation line holding an `=` cannot be told from
the next variable. `show-environment -s` prints each entry
as a shell statement with every `"`, `\`, `$` and backtick in the value
escaped, so the first unescaped `"` ends a value on every supported release and
the whole environment is one command. Only that escaping is undone: tmux 3.4
and later also escape bytes for display, `$` among them, in both listings
alike, so a value read whole matches the same value read by name.

## tmux 3.3 through 3.4 send `run-shell` output to a pane

`Server::run_shell` reads the command's output from the client's stdout,
which tmux writes with `cmdq_print` when it has no pane to write into. Three
releases do not: 3.3, 3.3a and 3.4 replaced that branch in
`cmd_run_shell_print` with one that finds a pane and appends to its copy-mode
buffer instead. The command still runs and tmux still exits zero, so the caller
is handed an empty listing for a command that printed.

That empty listing cannot be told from a command that printed nothing, so on
those releases the crate refuses with `Error::CapabilityDefective`. `require`
cannot express this: it asks for a minimum release, and a minimum would refuse
3.2a, which works. The error names the defective range instead.

The range was read from the release tarballs of 3.2a, 3.3, 3.3a, 3.4, 3.5,
3.5a, 3.6 and 3.7b, and confirmed by building 3.2a, 3.4 and 3.7b and running
`run-shell` against each: 3.4 returns an empty stdout with status zero where
the others return the output.

The compatibility lanes found this. The tmux the local gate runs is outside the
range.

## A `run-shell` command can end tmux 3.5 through 3.7c

When a client has gone and the command it gave `run-shell` then prints or
fails, tmux writes to a client without a connection and crashes. Every session
on the server is lost. The [check in tmux 3.7c](https://github.com/tmux/tmux/blob/3.7c/file.c#L184-L191)
does not look for a dead client, and the [one in tmux 3.8](https://github.com/tmux/tmux/blob/3.8/file.c#L184-L192)
does.

`Server::run_shell` is open to this: the crate ends its tmux client when the
call runs past `Server::default_timeout` or its future is dropped. On 3.5a, 3.6,
3.6b, 3.7 and 3.7c, each of three calls in both clients that ran past the
timeout ended the server. On 3.8 none did. Its documentation names
`Server::spawn_shell` as the way out.

No other request has a client that waits for a command. `Server::spawn_shell`
runs its command without one. The rest use `run-shell -C`, which runs no shell:
tmux refuses the text and answers
[before it reads from any client again](https://github.com/tmux/tmux/blob/3.7c/cmd-run-shell.c#L184).
Calls of an owned program were cut short 280 times on each of 3.6, 3.6b, 3.7
and 3.7c, and no server ended.

The same crash happens on 3.5 through 3.7c for any tmux command if a caller's
own deadline or cancellation stops the client while a user's `after-<command>`
hook runs a `run-shell` job that prints or fails. The crate imposes no short
internal timeout on program requests that would kill a client ahead of the
caller's limit.

## Delayed pane exit reports

On some tmux builds before 3.6 linked with `libutempter`, a retained pane
can report `pane_dead=1` while both `pane_dead_status` and
`pane_dead_signal` are empty. The `pane-died` hook can arrive late too.
The [upstream fix](https://github.com/tmux/tmux/commit/fa5f3cef3d651b0eb9abfa77fc37ccade81679b5)
signals tmux to check for child exits after removing a terminal record.
Use tmux 3.6 or newer, or a build with that patch, when you need prompt
exit reports.

On Linux arm64, 24 trials per build ran a child that exited 37 with
`remain-on-exit` enabled. A `pane-died` hook signalled a `wait-for` channel.
The test checked the channel and the retained status within two seconds.

| tmux build | Late reports through tmux | Late reports through Rust |
| --- | ---: | ---: |
| Ubuntu 3.4-1ubuntu0.3 | 4 | 1 |
| Upstream 3.4 with `--enable-utempter` | 3 | 1 |
| Same build with the two-line fix | 0 | 0 |
| 3.8 | 0 | 0 |

The Ubuntu package used `libutempter0` 1.2.1-3build1. In each late native
trial, another child exiting made status 37 visible. The Rust trials used
`TestServer`, `Pane::respawn` and `Server::wait_for_channel`.
`Pane::wait_for_exit` keeps polling for a status or signal when the dead
flag arrives first. If the report never arrives within the budget, the
result is `PaneExit::TimedOut`.

## An owned program starts behind a placeholder

`Session::with_program` reads a program's exit after the program has ended.
tmux keeps a pane whose process has exited only while `remain-on-exit` is on
for that pane, and reports the status or the signal from the kept pane
([`server-fn.c`](https://github.com/tmux/tmux/blob/3.3a/server-fn.c#L329-L346),
[`format.c`](https://github.com/tmux/tmux/blob/3.3a/format.c#L1773-L1803)).
The option can be set on a pane only once the pane exists. A program started
by `new-window` can end before the option arrives, and tmux then removes the
pane and the status with it. Setting the option on the session would change
the session's other panes.

The window therefore starts with a placeholder in its pane, a shell that turns
into `sleep 2147483647`. The crate sets `remain-on-exit` on that pane, then
replaces the placeholder with `respawn-pane -k`, so the option is in place
before the program runs. tmux passes two or more arguments to `execvp` as they
are ([`spawn.c`](https://github.com/tmux/tmux/blob/3.3a/spawn.c#L425-L453)).

The placeholder's command ends in a token that only this start has, and tmux
gives it back in `#{pane_start_command}`.

### Token check before touching a pane

The pane that `new-window` reports is
not enough to go by. A user's hook can print that line too, for any pane, with
`display-message -p -t <pane> '#{E:hook_flag_F}'`, and a window that tmux
refused has no other line. One more command in the hook, and the client exits
with 0 as well. The start sets and runs nothing in a pane that has
not been seen with the token, and the option, pipe and respawn commands each
check it again under `if-shell -F`. When the reply names no such pane, the start looks for the
token in all panes, removes the placeholder if there is one, and returns an
error that names no pane. The record described below ends in the token too, so a
look, a read, a signal or a removal never takes the pane of another scope's
program for its own.

tmux also writes `Pane is dead` and the status into a pane it keeps. The crate
sets `remain-on-exit-format` to an empty string on the pane, which writes
nothing
([`server-fn.c`](https://github.com/tmux/tmux/blob/3.3a/server-fn.c#L348-L361)),
so `Program::output` returns only what the program printed.

The exit is read from `pane_dead_status` and `pane_dead_signal`, so the
program run needs tmux 3.6, which is `since::PROGRAM_OWNED`. Before 3.6 a tmux
built with `libutempter` can leave both empty for a program that has ended
([Delayed pane exit reports](#delayed-pane-exit-reports)), and the program
would read as one still running. `Session::run_program`,
`Session::with_program` and `Session::try_with_program` compare the daemon's
release before they ask for the window. An older daemon gets
`Error::UnsupportedCapability` and keeps the sessions, windows and panes it
had.

### Open panes and user pipes

tmux records the exit when it collects the process, and closes the pane only
once the pane's output is read and its pipe has taken it
([3.6 `window.c`](https://github.com/tmux/tmux/blob/3.6/window.c#L369-L384),
[3.8 `window.c`](https://github.com/tmux/tmux/blob/3.8/window.c#L494-L516)). Until then
`pane_dead` is 0 and `pane_dead_status` has the status. A process the program
left on its terminal, or a pipe that is not read, can keep it so for good.
`Program::wait` therefore takes the recorded exit for the end, and not
`pane_dead`. `Pane::wait_for_exit` still needs both.

Removing a pane cuts off what its pipe has yet to take, which would shorten a
user's log. While the pane has a pipe, `Program::wait` therefore goes on until
tmux has closed the pane or the caller's time is up, and returns the recorded
exit then. This does not hold up a program whose child goes on writing, because
tmux looks at the pane again
[each time the pipe is empty](https://github.com/tmux/tmux/blob/3.7c/cmd-pipe-pane.c#L210-L219).
With a pipe that is read, it closed the pane at most 0.81 s after the exit in
135 runs with 1, 4 or 16 such processes, on 3.6, 3.7c and 3.8b. Without a pipe
there are three more looks, 120 ms apart, so that tmux can read the rest of the
output. While the pane is still open at the end of the wait, the output is
marked as truncated.

### Missing output tail and the drain pipe

The end of a program's output can be missing from the kept pane when the
program exits right after writing it. That happened on every release tested,
3.3a through 3.8, and more often before 3.7. The exit status and the signal
were exact in every run. tmux marks the pane exited when it collects the
process
([`server.c`](https://github.com/tmux/tmux/blob/3.3a/server.c#L481-L502))
and then closes the pane's terminal
([`server-fn.c`](https://github.com/tmux/tmux/blob/3.3a/server-fn.c#L319-L327)).
Through 3.6b it looks for unread output first only when the pane has a pipe
open
([3.3a `window.c`](https://github.com/tmux/tmux/blob/3.3a/window.c#L370-L385),
[3.6b `window.c`](https://github.com/tmux/tmux/blob/3.6b/window.c#L370-L384)),
and 3.7 looks for every pane
([3.7 `window.c`](https://github.com/tmux/tmux/blob/3.7/window.c#L372-L384),
[`CHANGES`](https://github.com/tmux/tmux/blob/3.7/CHANGES?plain=1#L50)).
Why output is still missed after that look is not established.

The crate opens `pipe-pane` to `exec cat >/dev/null` on the pane while the
placeholder runs, and `respawn-pane` keeps the pipe. A pipe that a user's hook
has opened by then stays instead, and gets the placeholder's one line too.

The pipe makes the loss rarer before 3.7 and does not end it on any release.
In one local measurement (no reproducer script is checked into this repository),
a Linux machine under load ran two programs through `Session::run_program`,
each on a private server: `sh -c 'printf "LAST-%s" "$1"; exit 7' sh N` 200
times and `seq 1 5000` 100 times. The table counts the runs whose last line was
missing. The 3.3a rows were measured before `Session::run_program` required
tmux 3.6.

| tmux | Pipe | Short line | End of `seq 1 5000` |
| --- | --- | --- | --- |
| 3.3a | no | 2 of 200 | 60 of 100 |
| 3.3a | yes | 0 of 200 | 1 of 100 |
| 3.7c | no | 0 of 200 | 6 of 100 |
| 3.7c | yes | 1 of 200 | 0 of 100 |
| 3.8 | no | 0 of 200 | 0 of 100 |
| 3.8 | yes | 0 of 200 | 2 of 100 |

A later measurement ran `sh -c 'seq 1 5000; exit 7'` through
`Session::run_program`, with the pipe, in batches of 60 on a loaded machine.
The last line was missing in 5 of 540 runs on 3.6b, in 5 of 540 on 3.7, and in
none of 120 on each of 3.6 and 3.8. The status was 7 in every run. With the
pipe, 3.7 did no better than 3.6b.

The pipe costs one `cat` process for each program, on every release, and
`Pane::is_piped` is true for the pane while the program runs. tmux 3.8 closes
the pipe when the program ends
([3.8 `server-fn.c`](https://github.com/tmux/tmux/blob/3.8/server-fn.c#L375-L379)),
and earlier releases keep it until the pane is removed. A test that reads a
program's output keeps the program running until the output is on the screen.

### Gone targets and replaced panes

`if-shell`, `run-shell` and `display-message` accept a pane target that no
longer exists
([`cmd-if-shell.c`](https://github.com/tmux/tmux/blob/3.8/cmd-if-shell.c#L49),
[`cmd-run-shell.c`](https://github.com/tmux/tmux/blob/3.8/cmd-run-shell.c#L51),
[`cmd-display-message.c`](https://github.com/tmux/tmux/blob/3.8/cmd-display-message.c#L46)).
With a client attached, the first two then expand formats for that client's
active pane
([`format.c`](https://github.com/tmux/tmux/blob/3.8/format.c#L7015-L7020)),
so a `#{pane_pid}` in them can name another pane's process. `Program` sends
two of the three with a pane target, and neither can act on another pane.
`Program::wait` and `Program::terminate` send `run-shell -C -t <pane>` with a
format that prints `#{pane_id}`, and a reply that names another pane is read
as the pane being gone. `Program::output` sends that probe, then
`if-shell -F -t <pane>` with a condition that compares `#{pane_id}`, then
`capture-pane -t <pane>`, which fails for a pane that is gone. When something
else removes the pane, `Program::wait` returns `PaneExit::Gone`, and
`Program::terminate` and `Program::output` return `Error::ObjectGone`.

A pane keeps its ID when it is respawned or moved, so the ID does not say that
the program is still in it. The start therefore records `#{pane_pid}` and
`#{pane_start_command}` in the option `@libtmux-program` of the pane, in the
command sequence that starts the program. The pane holds the program while both
are the recorded ones. tmux 3.8 and later leave `pane_pid` empty once the pane's
terminal is closed, and the start command is compared alone. `Program::wait`,
`Program::output` and `Program::terminate` ask tmux for this comparison in the
request that reads the pane. For a pane that holds something else, the first
two return `Error::ObjectGone` with `ObjectKind::Program` and the third sends
nothing. Once a `Program` handle has observed a replacement, it remembers it so
later calls on any clone and the scope's cleanup keep refusing that pane even
after a same-command replacement ends on 3.8+. Below 3.8 a respawn is seen
whatever it runs. From 3.8 on, a respawn with the same command, or with none,
is seen while its process is reported and is taken for the program after that.
tmux's message log (`tmux show-messages`) can still retain command arguments
after the pane is gone.

One command records both values, directly after `respawn-pane`. tmux runs a
user's `after-set-option` hook
([3.8 `cmd-set-option.c`](https://github.com/tmux/tmux/blob/3.8/cmd-set-option.c#L48))
and none after `respawn-pane`
([3.8 `cmd-respawn-pane.c`](https://github.com/tmux/tmux/blob/3.8/cmd-respawn-pane.c#L43)).
A slow hook between two commands would let another client put its own program
in the pane before the second value is recorded.

### Cut-off formats and the spare record

tmux 3.7 and newer give up on a format 100 ms after they began it and go on
with the part they have
([3.7 `format.c`](https://github.com/tmux/tmux/blob/3.7/format.c#L4194-L4207)),
so a daemon that is held up at that moment records less than both values. The
record therefore ends in the token of its start, which is there only when all
before it is. The sequence that starts the program makes a second record
directly after the first, and a start or a cleanup that finds the first one cut
off puts the second in its place. A later look at the pane could not replace it:
tmux 3.8 and newer no longer report the process of a program that has ended. A
user's `after-set-option` hook runs between the two and could have put another
process there, so with such a hook there is no second record. Cleanup removes
only a pane that is known to hold the program. When no record is whole, the
start and the cleanup return an error, and the pane stays.

Any other request can be cut off in the same way. A look at the program, a read
of its output and the removal of its pane are each asked for up to ten times.
In one local measurement (no reproducer script is checked into this repository)
on a machine with 20 cores and a load of 150, tmux 3.8b at `nice` 19 cut off
19 of 4,800 records. At a load near 200 three looks in a row were not always
enough. Other calls of the crate are not repeated and return an error
([#507](https://github.com/libtmux/libtmux-rs/issues/507)).

### Emptied panes on tmux 3.8 and later

tmux 3.8 added `respawn-pane -E`, which ends the pane's process and starts
none. From 3.8a on tmux takes the terminal's name from such a pane, and never
reports how the program ended
([3.8b `spawn.c`](https://github.com/tmux/tmux/blob/3.8b/spawn.c#L459-L467)).
The comparison therefore also asks for a `#{pane_tty}`, which a live program
that closed its terminal keeps. tmux 3.8 itself leaves the name
([3.8 `spawn.c`](https://github.com/tmux/tmux/blob/3.8/spawn.c#L458-L464)),
and no format was found there that tells an emptied pane from one whose
program ended. `Program::wait` then returns the program's own end, by the
hangup, `Program::output` returns what the pane shows by then, and the scope
removes the pane.

tmux 3.8 and later can lose the recorded exit of a program that has ended.
That happens when something else respawns the pane with the same command, or
with none, and tmux cannot start the process, and on 3.8 itself also when
something else empties the pane. A `Program::wait` that looks after that runs
to its deadline. `Program::terminate` sends nothing. On Linux the pidfd shows
that the program has ended, whatever process has its ID by then, and elsewhere
an ID is signalled only while tmux reports it.

### Cleanup and user hooks

The scope ends with `if-shell -F` on the same comparison and `kill-pane` in its
true branch, so tmux checks and removes in one step. `kill-pane` finds the pane
in whichever window it is, and removes the window when that was its last pane
and the session when that was its last window
([3.6 `server-fn.c`](https://github.com/tmux/tmux/blob/3.6/server-fn.c#L177-L192)).
A session of another client that shows nothing but that window ends too.
A pane that another client split off, swapped in or moved the program next to
stays. So does a pane that was respawned, with the options and the pipe that
the start gave it. A scope whose start failed or was cancelled ends in the same
way, and its pane can also hold the placeholder. A condition that tmux gave up
on reads as false. The scope therefore reads the pane after a refusal. It asks
again while the pane holds the program, and fails after ten refusals.

A user's hook runs on the commands the scope sends. When its command fails,
tmux exits with status 1 for a request it has carried out. A start that meets
this returns an error and removes its pane, and the error can name the step
and not the hook: a failing `after-set-option` hook reads as a rejected
`remain-on-exit`. A failing `after-kill-pane` hook changes nothing, because
the scope then finds the pane gone. A pane that a hook splits off the
program's window stays, and the window and session with it.

### Signalling with `terminate`

`Program::terminate` signals the process tmux started for the program.
`respawn-pane` and the `list-panes` that reports `pane_pid` go to tmux as one
command sequence, so the ID is known even for a program that ends or closes
its terminal at once. On Linux the client opens a pidfd for that ID and then
reads the pane again. It keeps the pidfd only if tmux has recorded no exit and
names no other process, so a process given the same ID later cannot receive
the signal. On other platforms the signal goes to the ID, and only while the
pane reports it.

`Program::terminate` reads the pane before it signals. A pane that something
else respawned is `ProgramStop::Unidentified`, also when the process it started
has ended. A pane that holds the program and has `pane_dead_status` or
`pane_dead_signal` is `ProgramStop::AlreadyEnded`: tmux has collected its
process.

`pane_dead` and `pane_pid` do not say whether a process has ended. A program
that ignores `SIGHUP`, closes its terminal and keeps running has no recorded
exit, and tmux reports it in three ways:

| tmux | `pane_dead` | `pane_pid` |
| --- | --- | --- |
| 3.6, 3.6b | 1 | the program's |
| 3.7, 3.7c | 0 | the program's |
| 3.8 | 0 | empty |

Through 3.6b a closed terminal is enough for `pane_dead`
([3.6b `format.c`](https://github.com/tmux/tmux/blob/3.6b/format.c#L1996-L2005)),
3.7 also asks for the exit
([3.7 `format.c`](https://github.com/tmux/tmux/blob/3.7/format.c#L2071-L2082)), and
3.8 reports no process once the terminal is closed
([3.8 `format.c`](https://github.com/tmux/tmux/blob/3.8/format.c#L2579-L2585)).
The pidfd reaches such a program on every release. Removing its pane does not
end it.

### Reading output and truncation

A program that is still printing moves its scrollback between the probe and
the capture of one read, and the read is then refused as
`Error::CaptureRangeChanged`. `Program::output` tries three times, 120 ms
apart. `Session::run_program` returns its report anyway: it reads the screen
alone, which has no scrollback to compare, and sets
`ProgramOutput::is_truncated`. When that read fails too, the report holds the
exit and no lines.

`ProgramOutput::is_truncated` is set as well when tmux dropped rows. A pane
whose scrollback has reached `history-limit` loses its oldest tenth
([3.6 `grid.c`](https://github.com/tmux/tmux/blob/3.6/grid.c#L373-L396)). Only
tmux 3.8 and later count those rows, in `#{history_collected}`
([3.8 `grid.c`](https://github.com/tmux/tmux/blob/3.8/grid.c#L448-L475)), and
they do not count rows that `clear-history` or the program itself cleared. The
length of the scrollback says nothing either: it gets shorter when the window
gets higher or wider. The placeholder therefore prints a mark before the
program starts, one blank cell in a colour of its own, and scrolls it off the
screen. `respawn-pane` clears the screen and keeps the scrollback, so the mark
stays the oldest row until tmux drops it. `Program::output` reads that row with
`capture-pane -e` after it has read the others, and takes the output for whole
only while the mark is there. The mark is not in the output. Any other capture
of the pane's scrollback starts with one blank row. A start waits up to five
seconds for the mark, and without it every output is marked.

The flag is set for a program on the alternate screen too: the read returns the
scrollback and that screen, and the rows the main screen showed are in neither.
The screen is looked at before the rows are read. The read is refused when the
program has turned to the other screen in between, as it is when the scrollback
has moved.

tmux deletes the rows below the cursor as a window gets lower, before it moves
any into the scrollback
([3.6 `screen.c`](https://github.com/tmux/tmux/blob/3.6/screen.c#L377-L391)).
The flag is therefore set in a pane that is lower than it was when the program
started. tmux keeps no trace of the heights in between. Rows that were deleted
are not noticed once the pane is at least as high as at the start, for example
after a taller client has come and gone.

`pane_dead_signal` is a number on Linux, such as `15`, and a name such as
`TERM` where the platform has `sys_signame`
([`tmux.c`](https://github.com/tmux/tmux/blob/3.3a/tmux.c#L266-L277)).
`PaneExit::Signalled` holds the text tmux reports.

## Muting a control-mode pane kills the server before tmux 3.7

`ControlSender::mute_pane` takes a pane out of a control client's stream with
`refresh-client -A <pane>:off`. On 3.2a, 3.4, 3.5a and 3.6b that call can kill
the tmux server outright, and the crate pauses the pane instead below
`since::CONTROL_PANE_OFF`.

tmux keeps one read buffer per pane and one offset into it per consumer, and
drains the buffer up to the least-advanced offset. `control_pane_offset`
returns nothing for a pane that is off, so the pane's offset stops holding the
buffer back while the output blocks already queued for it stay queued. The
next drain moves the base offset past that offset, `window_pane_get_new_data`
computes `used = offset - base_offset` as an unsigned subtraction, and the
result wraps: `control_append_data` reads from a pointer far past the buffer
and the server segfaults. Every command after it reports `server exited
unexpectedly`.

Pausing also takes the pane out of the stream, and `control_pause_pane`
discards the pane's queued blocks as it pauses, on every supported release, so
no stale offset is left behind. tmux keeps draining a paused pane's terminal.
A pane that is off can stop pty reads when all attached clients are control
clients unable to consume it. An attached human client clears that condition
in `server_client_check_pane_buffer`.
Below 3.7 the crate gives up that back-pressure to keep the server up.

tmux 3.7 added the same discard to `control_set_pane_off`. The range was
measured: a fixture that floods three panes, mutes them mid-write and then
checks the daemon is still running kills 3.2a, 3.4, 3.5a and 3.6b on every run
and leaves 3.7b up. That fixture is
`real_tmux_compat_muting_a_producing_pane_leaves_the_server_up`. It needs output
queued at the moment of muting. Muting an idle pane never reaches the defect,
which is why the flood test beside it passed on every release.

The defect first showed up as an intermittent failure in a `tmux-mcp` test that
asserted a tool accepted the arguments its schema describes. tmux reports a
dead server the same way it reports a refused command, so the assertion blamed
the arguments. `TestServer::daemon_state` was added for this: a test cannot
tell the two apart from the reply, but the fixture is the daemon's parent and
can.

## A live pane can leave a control connection's output coverage

On tmux 3.7 and 3.8, moving a watched pane into a window outside the control
client's current session stops its output notifications while the pane and
connection remain live. A same-connection `list-panes -s` omits the pane;
`list-panes -a` still includes it. Linking the destination window into the
current session restores membership, including when another link to that
window is unlinked.

`PaneOutput` rechecks session membership after topology notices or a subscriber
gap, and ends with `PaneOutputEnd::PaneOutsideSession` when the pane exists
only outside that session. The opening path makes the same check. A server-wide
absence is `PaneOutputEnd::PaneGone`. The stream keeps each pending check until
its result has been consumed, coalescing later notices into another check.

`an_open_pane_stream_reports_a_move_out_of_its_session` reproduces the silent
open stream. `opening_a_pane_stream_checks_its_current_session_membership`
moves the pane from a `client-attached` hook. The linked-window regression
keeps receiving through one remaining link and ends after the last unlink.
A departure and return between checks can go undetected; these observations
do not prove uninterrupted output coverage.

Upstream's [`control_write_output`][control-output] checks the session's window
links. [`server_client_check_pane_buffer`][pane-buffer] disables pty reads only
when its client scan leaves every attached client unable to consume the pane.
Resuming starts at tmux's current offset, so only pending pty data can become a
backlog; data already read while muted is not replayed.

[control-output]: https://github.com/tmux/tmux/blob/3daf2632b4ce37df86796eda1a840a150b7b7b5f/control.c#L618-L639
[pane-buffer]: https://github.com/tmux/tmux/blob/3daf2632b4ce37df86796eda1a840a150b7b7b5f/server-client.c#L2116-L2205

## Asking for the clipboard can kill tmux before 3.6a

`refresh-client -l` asks an attached client's terminal for its clipboard. On
3.3a, with a client attached from an `xterm-256color` or `tmux-256color`
terminal, the command never answers: the caller reads `server exited
unexpectedly` and the server is gone. The same request with `screen` or `vt100`
as the terminal leaves 3.3a up. 3.2a and 3.3, below the supported floor, stop
the same way.

On 3.4 through 3.6 the command returns, but the server stops if the client then
leaves, killed or detached, before its terminal answers: on 3.5, 3.5a and 3.6
every time, on 3.4 some of the time. 3.6a, 3.6b, 3.7c and 3.8 survive both.
tmux 3.6a's changes include "Newer libevents do not allow event_del on a zero'd
event", which fits a pending query's timer being torn down with the client, so
the outcome on the older releases may depend on the libevent they link. With no
client attached the command only reports that there is no current client, so
the defect needs a real terminal to show.

The crate has no typed clipboard request, so the guard sits on the raw path: a
command whose name tmux resolves to `refresh-client` and that carries `-l` is
refused below `since::CLIPBOARD_QUERY`, 3.6a, before anything in its batch
runs. The registry entry is `clipboard-query`.

Both ranges were measured by attaching a client through a pseudo-terminal and
sending the command from a second process, then, for the later releases,
killing or detaching that client before it answered.
`cmd_refresh_client_clipboard` is the same in 3.3 and 3.5a, so the fault lies
in the terminal query it starts, not in the command.

## A one-binding key listing goes to the message log on tmux 3.7 through 3.7c

`list-keys` gained `-F` in 3.7, and in the same release its print loop reads
`if ((single && tc != NULL) || n == 1) status_message_set(...)`: a listing of
exactly one binding becomes a status message instead of a line of output. With
no attached client the message goes to the server's message log. The command
still exits zero, so `list-keys -T <table>` on a table holding one binding
answers with nothing, in the `bind-key` form and the `-F` form alike.

`Server::typed_key_bindings` therefore never passes `-T`. It lists every table
and narrows the rows itself, and a listing of every table holds one binding only
on a server with a single binding left. `Server::key_bindings` still sends
`-T`, because it returns tmux's own lines, and its documentation names the
defect.

The condition is in the source of 3.7 and 3.7c and gone from 3.8. Measured,
3.7c prints nothing for a one-binding table and 3.7d prints it.
`real_tmux_compat_key_bindings_read_as_fields` binds two one-binding tables,
and fails on 3.7c when `-T` is sent.

<a id="tmux-cannot-withdraw-a-queued-wait-for-client"></a>

## Older tmux releases retain disconnected `wait-for` clients

tmux queues a `wait-for` client on the channel. On affected older releases,
`cmd_wait_for_signal` releases every waiter it finds and keeps the signal
only when it finds none; `cmd_wait_for_unlock` grants the lock to the first
client queued for it. The older `server_client_lost` cleanup leaves
`wait_channels` untouched. The client leaves the `clients` list, so
`cmdq_next` never runs its queue again, and the queued item still holds the
reference `cmdq_append` took: one client struct and one queue item leak,
and the channel keeps an entry that can never act.

tmux 3.8 fixes disconnected-client cleanup. Its
[`server_client_lost`](https://github.com/tmux/tmux/blob/7f2a35ad3321f9ba57a1062ca73b1f3ff26aca53/server-client.c#L505-L506)
calls
[`cmd_wait_for_client_lost`](https://github.com/tmux/tmux/blob/7f2a35ad3321f9ba57a1062ca73b1f3ff26aca53/cmd-wait-for.c#L483-L515),
which removes the client's queued waiters and lockers.

On affected older releases, a client killed for running out of time takes
the channel's next signal, or its next lock, with it. `internal::wait_for`
retains its client instead of killing it on every supported release. Its
dispatch has no deadline of its own (`CommandRequest::without_deadline`, the
only request without one), and the caller's deadline ends the wait while the
client stays. A lock granted after its caller gave up unlocks at once. A wait's
client stays parked on the channel, at most one per channel per handle, so a
second wait joins it instead of adding a second waiter. When the signal that
releases a parked client arrives with no caller left, `ChannelWaits` keeps it,
as tmux keeps a signal nobody is waiting on; tmux cannot tell that a parked
client has no caller.

That leaves two gaps. Another process that waits on the channel afterwards does
not see a signal kept this way: tmux spent it on the parked client, and the only
way to put it back is `wait-for -S`, which would release somebody else's wait.
And `Server::shutdown` kills parked clients instead of waiting on tmux; on
affected older releases, the tmux registration remains on any channel that
still had one parked.

A blocking `wait-for` needs a separate client when a control connection is open.
`cmdq_fire_command` writes the block's `end` guard as soon as `entry->exec`
returns, and `cmd_wait_for_wait` returns `CMD_RETURN_WAIT` with its item still
on the queue, so a control client is told the command finished and then runs
nothing else until the channel releases it. Measured through the crate on
3.7d, a routed `wait_for_channel` on a channel nobody signalled returned
`Signalled` in 190us, and the next routed call answered nothing within two
seconds. The Tokio server sends waits and locks through an ordinary client
bound to the connection's daemon. Signals and unlocks can use the control
connection. The low-level control sender refuses a blocking request before
putting it on the wire.

## Poll loops and deadlines that made tests flaky under load

Each of these passed locally for a long time and failed in CI, which has fewer
cores than a developer machine and runs the whole workspace at once. Raising a
timeout fixed none of them.

**Async poll loops sleep a millisecond.** The subprocess tests wait on a
separate process: a child writing its PIDs to a file, or a process to become
reapable. Written with `tokio::task::yield_now`, the waiting task never gives
up its worker thread, so on a two-worker runtime it competes for a core with
the process it is waiting for, and misses its deadline because of that. They
sleep a millisecond instead, which still looks far more often than anything
being waited on can change.

**Two deadlines of the same magnitude race.**
`never_observe_fallback_cleans_an_exited_leaders_group` set a 50ms lifecycle
timeout alongside a 50ms observer interval, and asserted the error was
`DaemonExited`. Under load the timeout fired first and the error was
`StartupTimedOut`, from a different path than the one under test. The timeout
now sits far above the interval. That costs the test no time, because the
observer notices a daemon that exits when it exits, not when the timeout
expires.

**A deadline under test must outlast setup.** Two subprocess tests gave the
executor a 100ms deadline and then read back a PID the child publishes on
startup. When the deadline fires first, the child is killed before it writes,
and the read waits out its own five seconds for a file nobody will write, so
the failure names the read instead of the deadline. Re-executing the test
binary takes longer on a CI runner than on a developer machine, which is why
only CI saw it. Shrinking the deadline to 1ms reproduces the failure every
time, which confirmed the mechanism.

**Blocking poll loops sleep too.** The fixture's shutdown polls for a daemon to
exit from inside `spawn_blocking`, and it did so with `std::thread::yield_now`.
That spin holds a core the daemon needs to handle the `SIGTERM` it was just
sent, so on a machine with fewer cores than the suite has concurrent fixtures
the grace window expires and cleanup reports that the daemon did not exit. It
never failed on a twenty-core developer machine and failed six tests on a
macOS runner.

In each case a test's deadline has to bound the part it is not testing, with
enough margin that the deadline never decides the result.

The fixture deadlines themselves stayed constants. Five seconds bounds a tmux
that starts with a core to spare. On a machine running several times its cores
in work it bounds nothing, and the fixture suite fails in a set that changes
between runs while every member passes alone. A defect fails the same tests
every time and load fails a different set each run, so telling them apart takes
several runs: a run that fails four tests followed by one that fails four
different ones points at load.

`LIBTMUX_TEST_TIMEOUT_SCALE` multiplies every fixture deadline. It is read
once, so two tests in a run cannot measure against different clocks, and never
goes below `1`, because nothing here wants a fixture to fail sooner. Unset, the
deadlines are unchanged. The scale only moves a ceiling. A test that
synchronises by sleeping still races, and the fix for that is to wait on the
event itself.

## How a fixture process idles without burning a core

The process fixtures used to hold a process open with `while :; do :; done`,
at nineteen sites, each burning a core for the length of its test. The suite
runs them beside tests that measure how long a child takes to start. A
twenty-core developer machine absorbed that; on a four-core runner it made
those measurements miss.

Two behaviours relied on the spin, so no single replacement fits every fixture:

- **A shell only runs traps between commands.** One blocked in `sleep` defers
  a TERM until the sleep ends, so the fixtures that assert on signal delivery
  broke when the spin became `while :; do sleep 30; done`. `sleep 86400 & wait`
  keeps the prompt handling, because a signal with a trap interrupts `wait`.
- **`exec` discards the shell's traps.** `exec sleep 86400` is a single process
  and burns nothing, but it replaces the shell, so any fixture that installed a
  trap first lost it.

Helpers that hold a trap use `sleep 86400 & wait`. Helpers that only have to
outlive an assertion use `exec sleep 86400`, which matters where the helper
carries an environment marker: a `sleep` child inherits it, and a scan that
counts marker-bearing processes then finds two where the test means one.

Measured by pinning the lib suite to two cores at eight test threads: one
failure in six runs before, twelve clean runs after.

## `Client` reads its attached session, window and pane by id

The format catalog gives `client_session` and `client_last_session` the
semantic owner `ClientAttachment` rather than `Client`, and leaves them
catalog-only, so the client snapshot has no session field. The classification
was recorded before its reason, and review stalled on whether an
attachment is part of a client's identity. That question has no useful answer:
identity here is `(ServerIdentity, client_name)`, and every other field in the
snapshot is mutable state too.

`format_cb_client_session` returns `c->session->name`. Creating `a:b`
produced `a_b` on tmux 3.3a, 3.4 and 3.6b. Versions 3.7b, 3.8 and 3.8a
kept `a:b`. All six rejected the plain target `a:b`. The same distinction
held for `c.d`. A session ID avoids parsing the name as a target.

A client's format tree resolves the whole chain as ids, which is what the
accessors use:

```console
$ tmux list-clients -F '#{client_session} #{session_id} #{window_id} #{pane_id}'
plain $0 @0 %0
```

`Client::attached_session`, `attached_window` and `attached_pane` each read one
id and hand it to the by-id lookup. `client_session` stays catalog-only, and
there is no `ClientAttachment` type: the catalog's owner records format
semantics and needs no public struct.

The window and pane accessors report the session's current window and pane,
which every client attached to that session shares. `curw` is a member of
`struct session`, not `struct client`, so one client changing the window
changes it for all of them. The pane follows from the window, because tmux
keeps no per-client focus.

## A session named with `:` or `.` needs a trailing `:` to be targeted

`Server::session` and `Server::has_session` find a session named `a:b` or
`a.b` on any release that keeps such a name at all, because they compare
`list-sessions` output in process instead of asking tmux to resolve a `-t`
target for that name. Building a `-t` target from the bare name misreads it on
every release: `cmd-find.c` splits the target on the first `:`, then on the
first `.` in whatever follows the colon, before it ever looks for a leading
`=`. `-t my.proj` reads as window `my`, pane `proj` in the current session.
`-t =my.proj` fares no better, because `=` only marks whichever piece the split
left it attached to as exact, and that piece is not the whole name.

Appending a trailing `:` sidesteps the split: `-t my.proj:` and
`-t =my.proj:` both resolve session `my.proj`, because the colon consumes
the split point and leaves nothing after it for `.` to divide. That works on
tmux 3.7a and later, which is also the range that keeps such a name instead of
rewriting or refusing it. Measured against 3.7a, 3.7c and master with
`display-message -t <target> -p '#{session_name}'`.

The name is still unsafe to hand out. Few people or tools write `name:`, an
ordinary `-t name` from either still misreads it, and a tmux older than 3.7a
never kept the name in the first place. `tmux-workspace` refuses `:` and `.` in
a `session_name` up front for that reason: `load` could not reliably run a
workspace again if most tooling cannot address its session. Code in this crate
that must build a `-t` target from something other than an ID resolves the
session first and targets it by `SessionId`, which parses with no split at all.

<a id="list-clients-omits-suspended-locked-and-exiting-clients"></a>

## `list-clients` can omit suspended, locked and exiting clients

Whether a suspended or locked client appears in `list-clients` depends on the
tmux release. Releases using `sort.c`'s `sort_get_clients` skip clients carrying
`CLIENT_UNATTACHEDFLAGS`, defined in `tmux.h` as
`CLIENT_DEAD|CLIENT_SUSPENDED|CLIENT_EXIT`. There, absence can mean temporarily
stopped rather than gone.

A caller acts on the difference. `Error::is_object_gone` decides whether to
discard a handle, and a client omitted while suspended is listed again when
its process continues: on `SIGCONT` for a suspended one, and when the
`lock-command` exits for a locked one. Locking is the more common route. It sets the same flag
through `server_lock_client`, so `Client::lock`, `Session::lock` and
`Server::lock_all` all reach it, and so does `lock-after-time`, with nobody
asking.

tmux publishes the difference outside the listing. `server_client_get_flags`
puts `suspended` in `#{client_flags}`, and `display-message` carries
`CMD_CLIENT_CANFAIL`, so a client it cannot resolve expands every format empty
and exits zero instead of erroring, while a client that is only stopped still
resolves and names itself. `Client::refresh` asks `display-message` only when
the listing misses. A reply that names the client and carries that flag is
`Error::ClientSuspended`; every other reply, including a probe that fails
outright, stays `Error::ObjectGone`. The probe can mark a suspended client as
suspended, and can never report a gone client as live.

Both mechanisms predate the supported floor (3.3a), so this needs no
version gate. The listing filter differs by release: 3.2a and 3.5a screen
`list-clients` on `c->session == NULL` alone, and `server_client_suspend` never
clears the session, so a suspended client stays listed there and the miss path
never runs. That was read from their sources, not measured. Because releases
disagree about whether a suspended client is listed, `Client::refresh` can
succeed on a stopped client that remains listed. The `ClientSuspended` error
comes from the missing-row probe; absence alone does not establish it.

## `display-message` falls back to the current pane when `-t` does not resolve

`display-message` looks like a way to ask tmux what a target resolves to, but
its entry declares two separate permissions to fail, and only one of them is
the `CMD_CLIENT_CANFAIL` described above:

```text
.target = { 't', CMD_FIND_PANE, CMD_FIND_CANFAIL },
.flags  = ...|CMD_CLIENT_CANFAIL,
```

`CMD_CLIENT_CANFAIL` governs `-c`: a client that does not resolve expands every
format empty, which the suspended-client probe relies on. `CMD_FIND_CANFAIL`
governs `-t`. An unresolvable `-t` leaves the target unresolved, so the formats
expand against the client's current pane and the command still exits zero:

```text
current window: @2
-t home:@99    -> @2
-t home:9      -> @2
-t home:nosuch -> @2
-t home:%99    -> @2    a pane id in a window target, still @2
```

A target that resolved and a target that fell back to the current pane give
the same reply. A test that asks `display-message` whether a rendering reaches
the right window passes whenever the right window is also the current
one, and a fixture that has just built the window makes it current. The first
version of `a_rendered_window_target_survives_a_renumber` shipped with that
probe, which could not fail.

A command whose target lacks `CMD_FIND_CANFAIL` refuses an unresolvable target
instead, which is what a probe needs. `select-window` is a cheap one, and it
leaves the current window alone when it fails. Measured on tmux 3.7c.

## A socket path does not identify a tmux server

`ServerIdentity` is a normalized socket path, and object equality includes it,
so `%0` on two different sockets are two different panes. It cannot separate
servers in time: the same socket can host more than one server in succession,
and the crate could not tell them apart.

Three tmux behaviours make that hazardous:

- the socket file outlives the daemon: it is still on disk after
  `kill-server`, and a replacement binds the same path;
- a replacement reissues ids from the start, so its first pane is `%0` too;
- neither the path nor the id carries any mark of which daemon it belongs to.

An unqualified ID can address the replacement daemon. A discovered handle
carries the issuing daemon's PID and whole-second start time. Both fields
are server-scoped. A PID reused within the same second is indistinguishable.

The native drivers read the pair with a nonce-bound `run-shell -C` diagnostic.
Using `display-message` here would run the user's `after-display-message` hook
on each discovery. A dependent command checks the expected pair in the same
tmux queue as its action. This also protects deferred cleanup after a restart.

The socket's inode would be a cheaper token, and measurement ruled it out: the
inode is unchanged across a restart, because tmux reuses the file instead of
recreating it.

## Limits on tmux output and concurrent dispatches

Two resources in the caller's process had no ceiling.

**Output.** Each dispatch drained stdout and stderr with `read_to_end`. A pane
with a long history, a buffer someone pasted a file into, or a `run-shell` that
keeps printing all answer with as many bytes as they have, so the operating
system decided when to stop, by killing the process. `OutputLimits` bounds the
read where the allocation happens, by taking `limit + 1` bytes and failing if
the extra one arrives.

A read over the limit fails. Cutting a listing between complete rows would
silently omit panes. Cutting it inside a field leaves an incomplete row,
which the decoder rejects.

tmux can also stop writing a row on its own. In tmux 3.8, format expansion
has a [100 ms limit][format-limit]. Delaying `pane_current_command` by
130 ms in a local build made `list-panes` exit successfully with a partial
row. `Window::panes` returned `Error::DecodeListing` at `pane_current_path`,
the next field. The reported field tells you where decoding stopped. A
slow lookup can be earlier in the row.

The built-in pane plans put `pane_current_command` last. tmux completes that
value and the row delimiter before it checks the budget again. The blocking
and Tokio clients then returned the full pane projection and intrinsic
snapshot with the command delayed by 130 ms. Delaying an earlier path lookup
still produced an incomplete row and a decode error. An explicit projection
keeps the field order its caller requested.

[format-limit]: https://github.com/tmux/tmux/blob/7f2a35ad3321f9ba57a1062ca73b1f3ff26aca53/format.c#L4750-L4767

The default is 32 MiB of stdout and 1 MiB of stderr, high enough that only
runaway output reaches it, and the error names the limit when it does. A budget
smaller than one listing row breaks every command: the crate's own snapshot
projection is a few hundred bytes, and a 64-byte budget was enough to fail
`new-session` during testing.

**Dispatches.** Nothing bounded how many tmux clients ran at once. A caller
that fans out, such as an agent driving the MCP server or a reconciler sweeping
every pane, turned its own concurrency into process, descriptor and memory
pressure. tmux serializes commands regardless, so the extra clients only
queued. `DispatchLimits` is a semaphore acquired before the request is
registered, so a refusal costs nothing. The command deadline starts before that
wait; an explicit admission timeout may shorten it but cannot extend it.

`Error::Overloaded` is separate from `Error::Timeout` because overload means the
work never started, so retrying is safe, while a timeout means tmux may have run
the command already.

Tests measure both limits. The admission test times twelve dispatches through
two permits and fails if they finish in less time than the rounds require. With
the limit raised to 64 they finish in 138ms, and the test fails.

## Control-mode limits and reply deadlines

A subprocess dispatch ends when its process does, which bounds it. A
control-mode connection reads a framed text protocol from a tmux that keeps
running, so only the framing stops a malformed or unexpectedly verbose answer
from growing without bound. Two shapes grow, each in its own way:

- a line that never ends, accumulated across reads because a cancelled
  `read_until` leaves its bytes behind for the next one;
- a `%begin` block whose `%end` never arrives, which grows one valid line at a
  time and so cannot be caught by a line budget.

`ControlLimits` bounds both. Neither is recoverable in place: the parser is
mid-frame and does not know where the next one starts, so the connection ends
and a caller who wants to continue attaches again.

Pending requests receive the frame reason. The first version reported
`ControlMode { kind: Closed }` to everything still waiting, which was true but
gave the caller nothing to act on: a caller who exceeded a budget can raise it,
where one who lost the connection can only reconnect.

The typed clients default to 8 MiB per line and 64 MiB for the whole command
response, including hook replies and the private fence.

Connections have a separate count. `ControlClientLimits` bounds the persistent
clients owned by one server, independently of `DispatchLimits`. Combining the
two would let a handful of long-lived watchers starve every short command.
Admission lasts until the control process is cleaned up, and a full lane
returns `Error::Overloaded` before another process starts.

Deadlines are split the same way. Before `ControlSender::reply_timeout`, the
server's `default_timeout` bounded both the opening handshake and every
command's reply, because attaching seeds it into the actor and the sender
together. The handshake forks tmux and waits for a server to come up; a command
is a round trip on a connection that is already open. A caller who wanted a
command to give up in 100 ms was also telling `attach` to fork a process in
100 ms, which a loaded machine cannot do, and three of this crate's own tests
were flaky for that reason.

The reply deadline sits on the sender, not in `ControlLimits` (which
`attach_with_limits` already threads through), because limits are fixed when
the connection opens and a sender's deadline is not. `ControlSender` is
`Clone`, and two clones of one connection can carry different deadlines; the
actor honours the earliest committed one, which
`the_earliest_committed_deadline_ends_the_connection` pins. A limit set once at
attach could not express that. The server keeps the connection budget and the
default every sender starts from.

## Which tmux releases the lanes build

The lanes, and the tmux release each one builds, are listed in
`.github/ci-matrix.txt`. Each runs the workspace.
Positive control fixtures require 3.7 or newer, while ordinary
operations, codecs and
polling still run on the older supported daemons. Separate 3.2a and raw 3.3
lanes prove the core refusal boundary. An exact 3.7 lane proves the known
`break-pane` refusal without treating that defect as a higher core minimum.

## Native buffer, `break-pane` and `split-window -p` defects

`optional_features` pins two native buffer defects: 3.3a falls back to the top
buffer when an explicit `-b` name is absent in `delete-buffer` or
`set-buffer -n`. Both require 3.4. `paste-buffer -b ... -d` explicitly checks
absence on 3.3a and remains available; managed staging requires safe abort
cleanup before creating its buffer. The same target exercises exact 3.7
`break-pane`, which can crash without a name and ignores an explicit name in
the multi-pane branch, and 3.4's broken `split-window -p` interval. Typed
percentage splits retain the portable `-l N%` lowering.

## tmux 3.3a frees an uninitialized layout error cause

tmux 3.3a leaves its layout error cause uninitialized when the serialized
header cannot be read, then formats and frees that pointer. Upstream
[f10854cf](https://github.com/tmux/tmux/commit/f10854cfc5e43f646b02b3031bfc4bc3f5f6c513)
initializes it; 3.4 is the first release with the fix. Typed window calls and
plans already validate layouts. Literal commands now reject unsafe operands
before the whole flat batch: a unique preset is safe unless `-o` skips preset
lookup, and a four-hex header followed by a comma and body reaches initialized
native error paths. `-n`, `-p`, `-E` and operand-free calls keep their native
behavior. This check does not establish that a serialized tree fits its target.

## Replacing the socket between preflight and `-C`

`optional_control` replaces the original socket between preflight and `-C`.
A version guard in the initial command queue is reached after control
initialization; the private inode alias prevents the replacement from being
acquired. The target also checks carrier lifetime, a native-valid long socket,
cancellation and the shared acquisition deadline.

## The macOS lane and what it found

The platform contract names macOS, and for a long time only Linux was tested.
macOS differs in what this crate depends on most: process groups, Unix
sockets, `waitid` and temporary paths. The lane runs the test suite, not the
whole gate, and only on master, because a macOS runner bills at ten times a
Linux one and the lints it would re-run give the same answer on every platform.

Its first run failed nine tests, from three causes. Finding the third took
three rounds of instrumenting.

**`/var` is `/private/var`.** Three tests compared a resolved path against the
raw temporary one. The library canonicalizes paths so that two selectors for
one endpoint compare equal; the tests' expectations were what assumed Linux.

**A blocking poll loop yielded.** The fixture's shutdown waited for the daemon
with `std::thread::yield_now` from inside `spawn_blocking`, holding a core the
daemon needed to handle the signal it had just been sent. This was the async
poll-loop defect above, in a blocking loop. It was a real defect, though not
the cause of the remaining failures.

**`killpg` returns `EPERM` on macOS.** The forced sweep of the leader's own
process group fails with "Operation not permitted" once the leader has exited,
on every fixture shutdown, while the leader itself is killed and reaped
successfully in the same cleanup. The daemon is gone, and nothing more can be
done about a group the kernel will not let the caller signal, so the fixture
accepts that errno on other platforms. On Linux the same result would be a real
permission bug, so it still fails there.

Diagnosing these needed more than `ShutdownFailed`, which covered four
different problems. `TestServerError` now carries the step that produced it,
so a failure on a runner nobody can log in to names its own step.

## On macOS a pane accepts about a kilobyte of input at once

The MCP server runs a command by typing a completion frame into the user's
own shell, so the command inherits the environment, traps and directory that
shell has. The frame is 2.6 KB for `sh` and 4.7 KB for `bash`. On macOS every
run using it lost most of the frame and then waited for a marker that could
never arrive.

**The limit applies to a burst of input, however it is split into lines.**
Measured on the macOS lane across `sh`, `bash` and `zsh`: a total up to 1024
bytes arrives whole, and past it the input is truncated or corrupted outright.
Splitting the frame into 158-byte lines and sending one `send-keys` for each
fails identically, so this is not `MAX_CANON`, which caps one line at 1024
bytes there against 4096 on Linux. It is the pty input queue, which drops
whatever a burst adds beyond its depth while the shell is busy instead of
reading, and a shell echoing a multi-kilobyte command line through its line
editor is busy. Linux delivers 8 KB intact through the same path with the
reader stalled for three seconds, so this does not reproduce there.

The fix is to send fewer bytes. The frame is written to a private file and the
pane is told to read it, which keeps the typed line to a few hundred bytes
whatever the frame contains. The line no longer carries the command either, so
its length no longer grows with the command; a command over 4 KB used to
produce a line that Linux truncated too.

**Three shell behaviours, each found by a failing test, fix how the pane reads
the file.** Sourcing it with `.` gives it its own scope for trap inheritance, so
`trap -p ERR DEBUG` inside reports nothing, the capture restores nothing, and
the command runs without the traps its shell had; `eval` introduces no scope
and keeps them. Under an inherited `DEBUG` trap that writes to standard output,
zsh captures that output into `$( cat frame )` and hands `eval` the trap's text
ahead of the frame, which then fails to parse; `$(<file)` runs no command for a
trap to precede. And dash accepts `$(<file)` and yields nothing, which would
hang a run, so every other shell reads through `cat`. That is safe, because a
shell without `$(<...)` has no `DEBUG` trap to capture.

## Listing methods return `Result` under the short name

Each listing had two forms from the start, and the short name went to the one
that discarded errors: `sessions()` returned `Vec<Session>` and dropped the
error, while `try_sessions()` returned `Result`.

A Rust caller reaching for `sessions()` expects fallible I/O to return
`Result`, and instead got a value indistinguishable from a healthy server with
nothing running. A status line can live with that. Anything that reconciles,
such as a supervisor, a cleanup pass or a workspace builder, reads "no
sessions" from an outage as an instruction to kill everything.

The names swapped. `sessions()` returns `Result`, and a caller who wants the old
behaviour writes `sessions().await.unwrap_or_default()`, which shows the discard
at the call site. An `_or_empty` twin of each listing existed for a while;
neither consumer crate called one, and the eleven of them were eleven ways to
discard an error by accident, so they were removed. The swap broke callers,
which costs least during an alpha.

## Fuzz targets for the parsers that read external bytes

Every surface that takes bytes this workspace did not write is fuzzed:

- the control-mode line parser (`control_line`), which reads from a tmux that
  keeps running, so it has to survive any malformed line;
- control-mode block framing (`control_block`): a stream read inside and
  outside `%begin` blocks, each closed block handed to the slots that assemble
  a chain's reply, checked that no line escapes its block and no reply holds
  blocks another command owns;
- the format-row codec every listing decodes through (`format_rows`), whose
  names, paths and titles users and programs write, checked by writing values
  the way each dialect of tmux prints them and decoding them back;
- the versioned filter-expression wire format (`filter_expr_json`), which can
  arrive from a config file, a CLI argument, or an MCP tool call, checked that
  what it accepts writes out and reads back as the same expression;
- the tmuxp-style workspace loader (`workspace_yaml`), which walks a
  hand-written nested document deciding what each value means;
- tmux-mcp's escape filter (`text_filter`), which reads pane output, checked
  that text written after a sequence tmux would have ended is never swallowed.

`fuzz/` is not a workspace member. It needs nightly and a sanitizer, and
`just check` has to stay runnable on stable, so it is excluded and reached
through `just fuzz <target>`.

Random bytes almost never produce a line beginning with `%`, so an unseeded
control-mode target spends its whole budget establishing that arbitrary input
is text and never reaches `%begin`, `%output`, or the block-number parsing that
correlates a result with its command. `fuzz/seeds/` carries those shapes,
including a line that is not UTF-8, because pane output is not required to be.
Only the seeds are checked in, not what the fuzzer discovers from them.
The stable workspace tests hydrate every checked-in format-row seed before the
weekly fuzzer uses it. This catches a catalog change that leaves a real sample
on the decoder's error path.

The `__fuzz_*` functions let `fuzz/` reach the parsers while they stay private.
They are behind `unstable-fuzzing`, which is not in `full` and which nothing but
`fuzz/` turns on. tmux-mcp's filter needs only `std`, so the target compiles
its source file instead of adding a feature to a published binary crate.

CI runs them weekly instead of on every push, because fuzzing finds defects by
running for longer than a push gate can wait. Each target's corpus is cached
between runs, since the corpus is what grows, and a crash is uploaded as an
artifact instead of left in a log.

## `public-api.txt` records the public surface

Once the `semver` recipe was dropped, nothing recorded mechanically how the API
changed between releases. `cargo-semver-checks` could not: it skips every lint
on a prerelease-to-prerelease step and then reports success. Human review does
not reliably notice a method whose signature changed.

`crates/libtmux/docs/public-api.txt` records every public item with its
callable or data signature, plus each non-blanket trait implementation.
`scripts/public-api/public_api.py` generates one record per line from rustdoc's JSON.
`just api` regenerates it and `just api-check` fails when the tree and the
record disagree, naming what moved.

It reports that a change happened and leaves whether it is allowed to the
person reading the diff. Any release before `1.0.0` may change the API, so a
semver verdict would add nothing.

It is built from rustdoc's JSON because that needs only the nightly toolchain
the fuzz targets already require. Methods, fields and variants have no
standalone path in that JSON, so each is attributed to the type that owns it:
an unqualified `sessions` would not say which handle it belongs to, and a move
between types would not show at all.

Attribution first reached only one level, and a struct-like variant's fields
sit one level further down. Nothing mapped them to their variant, so
`Error::LinkGone` recorded its fields as `kind` and `index`, bare names that
seven other variants of the same enum also use. The record carried 42 such
lines. Removing both of `LinkGone`'s fields and adding one produced a diff of a
single inserted line, because other variants still had fields named `kind` and
`index`, so the gate missed the kind of change it exists to report.
Variant fields are now attributed like everything else, which named 121 of them
and left no bare field records.

## `tmux-mcp` limits its own dispatches and output

`tmux-mcp` already capped what it returns, at 256 KiB of captured output and
eight concurrent tails. Those caps bound only the response. An agent that fans
out still started as many tmux client processes as it had questions, and
truncating a response afterwards does not free the memory the core already
allocated to read it.

The binary configures the `Server` it builds with a dispatch limit of four and
an output budget, which bound those costs where they are incurred. The limit is
four because tmux serializes commands on its own thread: past that, more
clients only queue, and an agent should wait in a bounded queue instead of
spawning a process per request.

The limits are on by default because an agent is the caller most likely to ask
for too much at once and least likely to notice that it did.

## Example coverage is counted per crate-root type

"Every public item has a runnable example" was a goal nobody counted. The first
count found 15 of the 67 types a caller reaches through `use libtmux::tokio::X` had no
example of their own, including `Server`, `Session`, `Window`, `Pane` and
`Error`, the pages a search lands on first.

Well-documented methods still leave a reader of the type's page with nothing to
copy, so the measure is per type: `Pane::id` inherits the example on `Pane`,
and counting accessors separately would bury the missing types under items
nobody needs an example for.

`just example-coverage` reports the count, and `example-coverage-check` fails
when a crate-root type has no example. The current count comes from that
command; this page does not track it.

The check first counted any example rustdoc would compile, and eleven of those
wrapped their body in a hidden function nobody called, so they never ran.
`just doctests-run` now runs them, so a counted example is one that runs.

Three doctests failed on their first run, each on a wrong belief this crate
held about tmux: `split` is detached by default, so focus does not follow the
new pane; a new session does not copy the server environment; and `status` is
not a flag, because tmux accepts `on`, `off`, and `2` through `5` for it. The
`status` case is why the option schema should come from tmux's own table
instead of a type inferred from the value, and its example says so.

## Waiting on a channel or a pane

Use `Server::wait_for_channel` when the program can signal completion with
`tmux wait-for -S <channel>` or `Server::signal_channel`. tmux handles the
two arrival orders differently.

- If clients are waiting, one signal releases all of them. A later wait needs
  another signal.
- If nobody is waiting, tmux saves the signal for the next wait. That wait
  consumes it.

If the program only writes to its pane, wait for the output instead.

The default build enables `blocking` and `query`. With default features
disabled, choose `blocking` or `tokio`. Neither client needs `query` for
these waits.

| Wait for | Method | Extra feature |
| --- | --- | --- |
| A literal byte sequence in the scrollback | `Pane::wait_for_text` | None |
| Captured text to stop changing | `Pane::wait_for_quiet` | None |
| A condition on captured lines | `Pane::wait_until` | None |
| Live output chunks | `Pane::stream_output` | `control-mode` |

The three polling methods return `PaneWait::Arrived` when the condition holds.
They return `PaneWait::TimedOut` at the deadline and `PaneWait::Dead` if the
pane or server disappears during the wait. A retained dead pane can still
satisfy the condition on its last capture. The outcome carries no output.

## Why pane waits poll the scrollback

A command can print more than a screen between two captures. In an early
test, `seq 1 100` pushed the opening marker off the screen. The closing
marker still gave us exit status zero, but we lost the output. A 300-character
line also appeared as four lines. Polling the available scrollback and joining
wrapped lines lets a wait find text above the screen or across a wrap. Text
tmux has already discarded is gone.

Polling also works on a handle from `Server::over_control_mode`. Its sender
can issue commands, but the receiver owns the connection’s `%output` events.
Reading those events inside a wait would take them away from the receiver.
`Pane::stream_output` opens its own control client. Choose it when you need
live bytes, including terminal escape sequences. A match can span chunks.

Compare both paths on the same pane with the Tokio benchmark. The
`test-support` feature supplies the private server.

```console
$ cargo bench -p libtmux --features tokio,test-support,control-mode --bench waits
```

In the original single-marker run, polling took 5.7 ms and streaming took
3.0 ms from dispatch to detection. The polling loop captures immediately,
then sleeps between captures while it waits for the marker.

The flood cases print 20,000 or 200,000 lines with `seq`. The shell prints
a unique marker after `seq` succeeds. The polled case captures the pane
until it finds the marker. The streamed case reads output while tmux
processes the input. The sample ends when tmux has acknowledged the command
and the reader has seen its marker. A gap in the output invalidates the sample.
Both streaming benchmarks stop after 20 seconds if either is still pending.

The single-marker sample uses the default queue limits. The flood
subscription allows one notice per possible output byte and 32 wire
bytes per notice. At 200,000 lines the limits are 1,601,024 notices and
about 49 MiB of wire data. The queue allocates space as notices arrive.

Earlier flood samples could finish on the terminal's echo of the typed
command while `seq` was still running. Use the benchmark above to compare
the two waits on the tmux release and machine under study.

## A just-forked pane is named `tmux` by `automatic-rename`

tmux reads `#{pane_current_command}` from the process in the pane's terminal
foreground. Between `fork` and `exec` that process is the forked server, whose
command line is `tmux`, so a pane that has not exec'd its shell yet reports
`tmux`. On a loaded machine, tmux 3.8a reported it for a fresh window's pane
for about 30ms.

Turning `automatic-rename` on in that interval names the window `tmux`. The
shell's first output marks the pane changed, but tmux renames at most once per
500ms, so a loader that returns first leaves the window named `tmux`. A run
of the tmuxp fixtures saw this on `env-variables` and `options`, the two
fixtures that set `automatic-rename` in a window's `options`.

`tmux-workspace` sets that one option after it has seen the first pane's cursor
move, the signal it already waits for before typing. When it does not wait,
because readiness is off or the pane has its own command, the option is set
straight after the window is made, as before. libtmux has no wait for a pane to
exec, which a caller that names windows this way would need.
