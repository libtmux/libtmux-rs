---
title: tmux MCP server for Rust
description: Run tmux-mcp or embed its typed tool surface in a Rust application.
port: rs
product: mcp
sidebar:
  label: Overview
  order: 0
cards:
  - label: Install
    href: '#install'
    body: Point an MCP client at this server.
  - label: Tools
    href: ./tools/
    body: Every MCP operation, with its arguments and results.
  - label: Guides
    href: ./guides/
    body: Connect a client and choose its tmux socket.
  - label: Topics
    href: ./topics/
    body: Toolsets, command waits, and capability discovery.
  - label: Examples
    href: ./examples/
    body: Run a Rust MCP client with a private tmux server.
  - label: Language API
    href: ./reference/
    body: Embedding and implementation types.
---

`tmux-mcp` serves tmux over MCP stdio. It provides topology discovery,
terminal capture, command execution, bounded waits, and a static capability
resource.

Building requires Rust 1.88 or newer. Running requires tmux 3.3a or newer. A daemon older than 3.3a is refused before any effect; see [tmux support](../../tmux/guides/tmux-support/).
Toolsets select inspection, management, execution, and teardown. Read
`tmux://capabilities` for the effective startup selection.

The Rust [Workspace Manager](../workspace/) is a separate crate. The current MCP catalog does not
include a workspace-file operation.

[Crate documentation and prerequisites](https://github.com/libtmux/libtmux-rs/blob/7927ba91d7566a7613fa2910993ac7a46c9f73db/crates/tmux-mcp/README.md).
