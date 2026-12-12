# Tokio driver design

The `libtmux::tokio` module shares creation requests, receipts and object keys
with `libtmux::blocking`. The architecture decisions
[ADR 0001](adr/0001-native-blocking-and-tokio.md) and
[ADR 0002](adr/0002-one-application-crate.md) describe the responsibilities of
`libtmux-core` and the two driver modules.

## Contents

- [Choose a connection](#choose-a-connection)
- [Recover a creation receipt](#recover-a-creation-receipt)
- [Bound parked clients](#bound-parked-clients)

## Choose a connection

A normal request runs a tmux subprocess. To consume pane output, acquire a
control client on a supported daemon with a compatible executable. A gap in
the output stream means some bytes were lost. A new capture can show what
is on the screen at that point. [Control and stream contracts](contracts.md)

## Recover a creation receipt

A failing after-hook can make tmux exit unsuccessfully after it created the
session. The error retains any confirmed creation receipt, including the
pane key. Use that receipt to inspect or clean up the session. Repeating
the creation when its effect is unknown can create a second session.

## Bound parked clients

`DispatchLimits::max_parked` defaults to 16 places shared by a server's clones
and its control-derived handles. Channel waits and queued locks use this
budget, leaving ordinary dispatch capacity available for signal and unlock.
Each place follows its client through reaping.

A timed-out wait stays on its channel. A later wait joins that client, and a
signal received with no caller left is retained until consumed. Retained
signals keep their places. Saturation refuses new clients with
`Error::ParkedLimitExceeded`; it never evicts a current generation's signal.
Fresh discovery of a replacement retires the prior generation's state and
cancels its parked clients. Their places return after reaping, and old
signals cannot satisfy waits on the replacement.

Literal raw `wait-for` commands and flat chains use parked capacity while
keeping the ordinary request deadline. Alias bodies and nested scripts are
not inspected; they retain their ordinary deadline and dispatch capacity.
