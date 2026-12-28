---
title: "Use the Rust workspace builder"
description: "Use the Rust workspace builder from application code."
port: rs
product: workspace
sidebar:
  group: Internals
  label: Guides
  order: 2
tableOfContents: true
---

Build a workspace by parsing its YAML and passing it to `WorkspaceBuilder`.
Install tmux first, then add the crate to a Rust project.
`--no-default-features` leaves out the [`cli` feature][cli-feature], which
builds the `tmux-workspace` command and its dependencies:

```console
$ cargo add tmux-workspace@=0.4.8 --no-default-features
```

The runnable [example](../examples/) also uses `libtmux` for its server handle.
It imports `libtmux::tokio::Server`, so enable the `libtmux`
[`tokio` feature][tokio-feature]:

```console
$ cargo add libtmux@=0.4.8 --features tokio
```

Add `tempfile`, which the example uses for the private socket directory:

```console
$ cargo add tempfile@3.27.0
```

Add the Tokio runtime at the release the example pins:

```console
$ cargo add tokio@=1.53.1 --features macros,rt-multi-thread,time
```

## Describe the session

Save this description as `dev.yaml`:

```yaml
session_name: dev
windows:
  - window_name: editor
    panes: [/bin/sh, /bin/sh]
```

In an async application, read the file with [`std::fs::read_to_string`](https://doc.rust-lang.org/std/fs/fn.read_to_string.html), parse it
with `Workspace::from_yaml`, and construct `WorkspaceBuilder::new(&server)`
using your libtmux server handle. `build(&workspace).await` returns the newly
created session.

## Preview before creating

Call `plan(&workspace)` on the builder before execution. Iterate over the
plan's `preview()` if you need to show the commands to an operator. Planning
itself does not test current session-name availability or execute commands.

If the requested session already exists, choose another name or explicitly
remove a session you own. Do not treat the error as a request to adopt it.
After a partial build failure, inspect the server before retrying.

## Save a live layout

Use `freeze(&session).await` to produce a new `Workspace`, then write its
`to_yaml()` output to a file. Review the resulting command descriptions before
loading the file later. [Topics](../topics/) explains what the export can
recover.

[Crate usage and dependencies](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-workspace/README.md)

[cli-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-workspace/Cargo.toml#L53-L59
[tokio-feature]: https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/libtmux/Cargo.toml#L60-L62
