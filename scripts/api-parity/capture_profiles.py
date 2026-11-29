#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Write a captures.json and its rustdoc inputs for the native API parity check.

Run from the workspace root with an output directory outside the checkout:
    uv run scripts/api-parity/capture_profiles.py /tmp/libtmux-api-profiles
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path


def profiles(packages: tuple[str, ...]) -> list[tuple[str, bool, list[str]]]:
    """Cover the shipping presets, individual features and joint control plans."""
    features: set[str] = set()
    for package in packages:
        with (Path("crates") / package / "Cargo.toml").open("rb") as manifest:
            features.update(tomllib.load(manifest)["features"])
    return [
        ("no-default", False, []),
        ("default", True, []),
        *((feature, False, [feature]) for feature in sorted(features - {"default"})),
        ("control-plan", False, ["control-mode", "plan"]),
        ("all", False, sorted(features - {"default"})),
    ]


def capture(destination: Path) -> None:
    packages = ("libtmux-blocking", "libtmux-tokio")
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
    compiler = subprocess.check_output(["rustc", "+nightly", "-vV"], text=True)
    host = next(
        line.removeprefix("host: ") for line in compiler.splitlines() if line.startswith("host: ")
    )
    records = []
    for name, defaults, features in profiles(packages):
        folder = destination / name
        folder.mkdir(parents=True, exist_ok=True)
        drivers = {}
        for package in packages:
            flags = [] if defaults else ["--no-default-features"]
            if name == "all":
                flags = ["--all-features"]
            elif features:
                flags.extend(["--features", ",".join(features)])
            subprocess.run(
                [
                    "cargo",
                    "+nightly",
                    "rustdoc",
                    "--locked",
                    "-j1",
                    "-p",
                    package,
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
            side = package.removeprefix("libtmux-")
            doc = folder / f"{side}.json"
            ledger = folder / f"{side}.txt"
            shutil.copyfile(target / "doc" / (package.replace("-", "_") + ".json"), doc)
            with ledger.open("w") as output:
                subprocess.run(
                    [sys.executable, "scripts/public-api/public_api.py", str(doc)],
                    stdout=output,
                    check=True,
                )
            drivers[package] = {"ledger": str(ledger), "rustdoc": str(doc)}
        records.append(
            {
                "name": name,
                "default_features": defaults,
                "features": features,
                "target": host,
                "drivers": drivers,
            }
        )
    (destination / "captures.json").write_text(json.dumps({"profiles": records}, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    capture(parser.parse_args().destination.resolve())
