---
title: "Rust workspace internals"
description: "Architecture and development interfaces of the Rust workspace builder."
port: rs
product: workspace
sidebar:
  label: Overview
  group: Internals
  order: 0
tableOfContents: true
---

Build and inspect tmux sessions from application code with the workspace
library. To load files from a terminal, start with the
[native CLI walkthrough](../guides/installation/).

## Builder pipeline

`Workspace::from_yaml` parses the description. `WorkspaceBuilder` turns it
into a command plan or builds a new session through a borrowed `Server`.
`freeze` reads a session back into workspace data. The caller supplies file
reading, the async runtime, command-line handling, and attachment.

## Read the implementation

- [Guides](./guides/) show builder setup and application code.
- [Topics](./topics/) explain configuration, behavior, and failures.
- [Examples](./examples/) exercise the builder through the language API.
- [API](../reference/) links the configuration and construction interfaces.

## Implementation scope

`tmux-workspace` creates a tmux session from a
YAML description.
The crate uses the public libtmux API and returns a typed session handle. A
separate `freeze` operation records an existing session as workspace data.

Building creates a new session. It refuses an already existing session with
the requested name, so repeated builds require a new name or explicit cleanup.

## Package and runtime

Add `tmux-workspace` separately from the core crate. Workspace creation and
freezing are asynchronous and require a running Tokio runtime and tmux on the
host. Before 1.0.0, breaking changes land only in minor releases (`0.x.0`),
and patch releases stay compatible within their minor series.

The parser records unknown keys in `unsupported_keys`. Review those lists
before building: an unrecognized field does not configure the created session.

[Crate documentation](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-workspace/README.md)
