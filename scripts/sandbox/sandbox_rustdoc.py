#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Run doctests in a private socket directory on Cargo versions without a doctest runner."""

from __future__ import annotations

import os
import sys

from sandbox_runner import main, restore_environment

if __name__ == "__main__":
    arguments = sys.argv[1:]
    command = ["rustdoc", *arguments]
    environment = dict(os.environ)
    restore_environment(environment)
    if "--test" in arguments:
        # Rustdoc can merge several live examples into one program sharing a socket.
        environment["RUST_TEST_THREADS"] = "1"
        if "--test-runtool" not in arguments:
            raise SystemExit(main(command, environment))
    os.execvpe("rustdoc", command, environment)
