---
port: rs
route: topics/waiting-and-retry
title: Waiting and retrying
description: Polling a condition instead of guessing a sleep, and tmux's own wait-for signal channel as the alternative to polling.
sidebar:
  label: Waiting and retrying
  group: Topics
  order: 8
tableOfContents: true
---

After sending input or starting a process, wait for the state your next step
requires. [Pane
interaction](../pane-interaction/#waiting-for-something-to-finish) covers
waiting for screen text. This page covers bounded polling and tmux's named
`wait-for` signal channels.

## Polling a condition

Polling checks a condition repeatedly until it succeeds or a deadline expires.
Set a deadline and choose an interval that limits unnecessary tmux commands.

For pane text, use the ordinary pane API's bounded wait. The fragments below
use an async client; the blocking equivalents omit `.await`.

### Examples

```rust
let outcome = pane
    .wait_for_text("ready", std::time::Duration::from_secs(5))
    .await?;
```

Check the returned outcome: arrival, timeout and a dead pane are distinct
results. A matching substring can also be an echoed command rather than its
output. [Capture pane output](../../examples/capture-pane-output/) has a
complete program that checks an entire output line, bounds its polling with
`tokio::time::timeout` and cleans up on failure. For another condition, use the
same deadline pattern around calls to the normal client. Preserve query errors
rather than treating them as an unmet condition.

## tmux's own wait-for channel

Use `tmux wait-for -S <channel>` to signal and `tmux wait-for <channel>` to
block until signalled. This avoids repeated screen captures when the command can
announce its own completion:

`Server.signal_channel` signals a channel.
`Server.wait_for_channel` waits with a timeout and returns a `ChannelWait`
indicating whether it was signalled or timed out.

```rust
server.signal_channel("built").await?;
let outcome = server.wait_for_channel("built", std::time::Duration::from_secs(5)).await?;
```

tmux remembers a signal sent before a waiter starts. The next wait on that
channel returns immediately, so completion is not lost when the command finishes
first.

A raw `wait-for` client can exit zero when the server dies, as well as when the
channel is signalled. Verify server liveness when a lost server must be treated
as a failed task.

Use a channel name specific to the task. A remembered signal can otherwise
satisfy an unrelated later wait.

<details>
<summary>tmux manual and source</summary>

The tmux manual describes [completion channels](https://github.com/tmux/tmux/blob/94796f6b1182507efac8a272fc309a79e22e58a5/tmux.1#L8715).
The [channel implementation](https://github.com/tmux/tmux/blob/94796f6b1182507efac8a272fc309a79e22e58a5/cmd-wait-for.c#L388)
retains an early signal until a waiter consumes it. Use a fresh channel name
for each operation.

</details>
