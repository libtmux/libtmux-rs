#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Count checked Rust examples on public type pages, resolving sibling-crate reexports."""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import Counter
from dataclasses import asdict, dataclass
from pathlib import Path

PACKAGES = (
    "libtmux",
    "libtmux_core",
    "libtmux_macros",
    "tmux_workspace",
    "tmux_mcp",
)
TYPES = {"struct", "enum", "trait", "type_alias", "proc_macro"}


def is_hidden(item: dict) -> bool:
    """Only an item's own bare `doc(hidden)` excludes its root alias."""
    for attr in item.get("attrs") or []:
        text = attr if isinstance(attr, str) else attr.get("other", "")
        tokens = re.findall(r'"(?:\\.|[^"\\])*"|[A-Za-z_]\w*|[^\s]', text)
        if tokens[:4] == ["#", "[", "doc", "("] and any(
            token == "hidden" and tokens[at - 1] in {"(", ","} and tokens[at + 1] in {",", ")"}
            for at, token in enumerate(tokens[1:-1], 1)
        ):
            return True
    return False


# Only count a block that rustdoc can compile. Its execution is measured by cargo test.
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})([^\n]*)\n(.+?)^ {0,3}\1[ \t]*$", re.MULTILINE | re.DOTALL)


def evidence(docs: str) -> str:
    kinds = set()
    for _, attributes, body in FENCE.findall(docs):
        tags = attributes.strip().split(",") if attributes.strip() else []
        tags = [tag.strip() for tag in tags]
        if not body.strip() or any(t == "ignore" or t.startswith("ignore-") for t in tags):
            continue
        if not all(
            re.fullmatch(
                r"rust|no_run|compile_fail|should_panic|standalone_crate|edition\d{4}|E\d{4}", t
            )
            for t in tags
        ):
            continue
        kinds.add(
            "compile-fail"
            if "compile_fail" in tags
            else "compile-only"
            if "no_run" in tags
            else "runnable"
        )
    return next(
        (kind for kind in ("runnable", "compile-only", "compile-fail") if kind in kinds), "missing"
    )


class CrateDocs:
    def __init__(self, path: Path) -> None:
        self.path = path
        doc = json.loads(path.read_bytes())
        self.index = doc["index"]
        self.root = self.index[str(doc["root"])]
        self.paths = doc.get("paths", {})
        self.local = {
            (tuple(info["path"]), info["kind"]): ident
            for ident, info in self.paths.items()
            if ident in self.index and info["crate_id"] == self.root.get("crate_id", 0)
        }
        # Rustdoc gives a derive's macro namespace a different ID from its source item.
        for ident in self.root["inner"]["module"]["items"]:
            item = self.index[str(ident)]
            if macro := item["inner"].get("proc_macro"):
                self.local[(self.root["name"], item["name"]), f"proc_{macro['kind']}"] = str(ident)


@dataclass(frozen=True)
class TypePage:
    public_path: str
    kind: str
    defining_crate: str
    source: str
    example: str


def pages(path: Path, nested: bool, module: str | None = None) -> dict[str, TypePage]:
    """The type pages of a crate root, or of one public module directly under it.

    A driver module such as `libtmux::blocking` is reached through the crate
    root the way a driver crate's root used to be, so naming it holds its types
    to the same rule without also following every other module.
    """
    entry = CrateDocs(path)
    crates = {entry.root.get("name", path.stem): entry}
    result = {}

    def visit(crate: CrateDocs, mod: dict, prefix: str, parents: set[tuple[Path, str]]) -> None:
        for identifier in mod["inner"]["module"]["items"]:
            item = crate.index[str(identifier)]
            if is_hidden(item) or item.get("visibility", "public") != "public":
                continue
            owner = crate
            inner = item["inner"]
            alias = item.get("name")
            if "use" in inner:
                use = inner["use"]
                alias = use.get("name")
                target = str(use["id"])
                if target in crate.index:
                    item = crate.index[target]
                else:
                    info = crate.paths.get(target, {})
                    if info.get("kind") not in TYPES | {"proc_derive", "proc_attribute", "module"}:
                        continue
                    if info["kind"] == "module" and not (nested or use.get("is_glob")):
                        continue
                    locator = info["path"]
                    sibling = locator[0]
                    if sibling not in crates:
                        crates[sibling] = CrateDocs(path.with_name(f"{sibling}.json"))
                    owner = crates[sibling]
                    local = owner.local.get((tuple(locator), info["kind"]))
                    if local is None:
                        raise ValueError(
                            f"{sibling}.json lacks {'::'.join(locator)} ({info['kind']})"
                        )
                    item = owner.index[local]
                if is_hidden(item):
                    continue
            kind = next(iter(item["inner"]))
            name = alias or item.get("name") or "?"
            label = f"{prefix}{name}"
            if kind in TYPES:
                span = item.get("span") or {}
                source = f"{span['filename']}:{span['begin'][0]}" if span else ""
                root = entry.root.get("name", path.stem)
                result[f"{kind} {label}"] = TypePage(
                    f"{root}::{label}",
                    kind,
                    owner.root.get("name", owner.path.stem),
                    source,
                    evidence(item.get("docs") or ""),
                )
            elif kind == "module" and (nested or inner.get("use", {}).get("is_glob")):
                key = (owner.path, str(item.get("id", identifier)))
                if key not in parents:
                    scope = prefix if inner.get("use", {}).get("is_glob") else f"{label}::"
                    visit(owner, item, scope, parents | {key})

    if module is None:
        visit(entry, entry.root, "", set())
        return result
    start = next(
        (
            item
            for identifier in entry.root["inner"]["module"]["items"]
            if (item := entry.index[str(identifier)]).get("name") == module
            and "module" in item["inner"]
            and item.get("visibility") == "public"
        ),
        None,
    )
    if start is None:
        raise ValueError(f"{path.stem} has no public module {module}")
    visit(entry, start, f"{module}::", set())
    return result


def report(
    path: str,
    strict: bool,
    nested: bool = False,
    output: Path | None = None,
    module: str | None = None,
) -> int:
    stem = Path(path).stem if module is None else f"{Path(path).stem}::{module}"
    try:
        found = pages(Path(path), nested, module)
    except (OSError, ValueError) as error:
        print(f"cannot verify {stem}: {error}", file=sys.stderr)
        return 1
    if output is not None:
        output.mkdir(parents=True, exist_ok=True)
        rows = [asdict(found[key]) for key in sorted(found)]
        (output / f"{stem.replace('::', '-')}.json").write_text(json.dumps(rows, indent=2) + "\n")
    counts = Counter(page.example for page in found.values())
    reached = len(found) - counts["missing"]
    scope = "public module" if nested else "module-root" if module else "crate-root"
    print(f"{stem} {scope} type pages with a checked Rust example: {reached}/{len(found)}")
    print(
        ", ".join(f"{counts[kind]} {kind}" for kind in ("runnable", "compile-only", "compile-fail"))
    )
    for label, page in sorted(found.items()):
        if page.example == "missing":
            print(f"  {label}")
    return int(strict and (not found or reached != len(found)))


def main(path: str) -> int:
    return report(path, False)


def main_strict(path: str) -> int:
    return report(path, True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--require-all", action="store_true", help="fail on missing example pages")
    parser.add_argument("--nested", action="store_true", help="also follow public child modules")
    parser.add_argument(
        "--directory", type=Path, help="directory containing all five published crates"
    )
    parser.add_argument(
        "--module",
        action="append",
        default=[],
        metavar="CRATE::MODULE",
        help="also check the types directly under a public module, such as libtmux::blocking",
    )
    parser.add_argument(
        "paths", nargs="*", help="rustdoc JSON files with sibling crate JSON alongside"
    )
    parser.add_argument(
        "--inventory",
        type=Path,
        help="write the public paths, source locations and example kinds per crate",
    )
    args = parser.parse_args()
    paths = args.paths
    if args.directory:
        paths.extend(str(args.directory / f"{name}.json") for name in PACKAGES)
    if not paths:
        parser.error("supply rustdoc JSON paths or --directory")
    modules = []
    for entry in args.module:
        crate, separator, name = entry.partition("::")
        if not separator or not crate or not name or "::" in name or args.directory is None:
            parser.error("--module needs CRATE::MODULE and --directory")
        modules.append((str(args.directory / f"{crate}.json"), name))
    raise SystemExit(
        max(
            [report(path, args.require_all, args.nested, args.inventory) for path in paths]
            + [
                report(path, args.require_all, args.nested, args.inventory, name)
                for path, name in modules
            ]
        )
    )
