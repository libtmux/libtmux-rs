---
title: "Rust workspace builder behavior"
description: "Internal configuration, application, and failure contracts of the Rust workspace builder."
port: rs
product: workspace
sidebar:
  group: Internals
  label: Topics
  order: 1
tableOfContents: true
---

A Rust workspace describes a new session. Parsing reads the description;
planning builds an inert sequence of operations; building executes it on a
server.

## Configuration

`Workspace::from_yaml` accepts session, window and pane data. The configuration supports working directories,
commands, environment variables, options, focus, and layouts. Unknown keys are
listed in `unsupported_keys` and ignored.
Review `unsupported_keys` before building so an unrecognized field does not
leave the session missing an expected setting.

A pane's working directory overrides its window's directory, which overrides
the workspace's directory. The parser and builder own the supported configuration fields.

## Preview and execution

`WorkspaceBuilder::plan` does not contact tmux. Its `preview` exposes the
commands and references to objects that later operations will create. This is
a construction plan, not a reconciliation of an existing session.

`build` validates the window layouts and then runs the plan. It does not look
for an existing session first: tmux refuses a session name that is already in
use, and `build` returns that refusal as an error. A creation that tmux does
not acknowledge returns `BuildError::CreationUnconfirmed`, and no session is
adopted by name. A failure after the session exists leaves a partial
workspace, so inspect the dedicated server and decide whether to keep or
remove it. `build_or_cleanup` kills that session when the build fails, and
returns `BuildError::Cleanup` with both errors if the kill fails too.

## Freeze a running session

`freeze` captures windows, panes, working directories, and focus into a
`Workspace`. `to_yaml` serializes that description, and `from_yaml` reads it
back. This recovers structure rather than a process checkpoint: tmux cannot
recover the original command line from the current foreground program alone.

Review exported commands before using the file as a launcher. Freezing does
not preserve application memory, terminal history, or files on disk.

[Builder implementation](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-workspace/src/lib.rs); [Freeze implementation](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-workspace/src/freeze.rs).
