#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Write a captures.json and its rustdoc inputs for the native API parity check.

Run from the workspace root with an output directory outside the checkout:
    uv run scripts/api-parity/capture_profiles.py /tmp/libtmux-api-profiles

Builds `libtmux` with both clients and with each client alone under matched
capability features.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import profiles


def capture(destination: Path) -> None:
    root = Path.cwd()
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
    compiler = subprocess.check_output(["rustc", "+nightly", "-vV"], text=True)
    host = next(
        line.removeprefix("host: ") for line in compiler.splitlines() if line.startswith("host: ")
    )
    records = []
    mixed = profiles.required_profiles(root)
    extra, _ = profiles.single_client_profiles(root, mixed)
    for name, (defaults, features) in sorted((mixed | extra).items()):
        folder = destination / name
        folder.mkdir(parents=True, exist_ok=True)
        if name == "all":
            flags = ["--all-features"]
        else:
            flags = [] if defaults else ["--no-default-features"]
            flags.extend(["--features", ",".join(sorted(features))])
        subprocess.run(
            [
                "cargo",
                "+nightly",
                "rustdoc",
                "--locked",
                "-p",
                profiles.FACADE,
                "--lib",
                *flags,
                "--",
                "-Zunstable-options",
                "--output-format",
                "json",
                "--document-hidden-items",
            ],
            check=True,
        )
        doc = folder / f"{profiles.FACADE}.json"
        ledger = folder / f"{profiles.FACADE}.txt"
        shutil.copyfile(target / "doc" / f"{profiles.FACADE}.json", doc)
        with ledger.open("w") as output:
            subprocess.run(
                [sys.executable, "scripts/public-api/public_api.py", str(doc)],
                stdout=output,
                check=True,
            )
        records.append(
            {
                "name": name,
                "default_features": defaults,
                "features": sorted(features),
                "target": host,
                "ledger": str(ledger),
                "rustdoc": str(doc),
            }
        )
    (destination / "captures.json").write_text(json.dumps({"profiles": records}, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    capture(parser.parse_args().destination.resolve())
