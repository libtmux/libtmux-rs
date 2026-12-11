"""Read the records of a public API inventory and say which client each belongs to.

`crates/libtmux/docs/public-api.txt` holds the facade and both native clients.
A record belongs to a client when its declaration path is under that client's
module, so each client's surface is one subtree of one file.

>>> client_of("struct libtmux::tokio::Server")
'tokio'
>>> client_of("impl Clone for libtmux::blocking::Server")
'blocking'
>>> client_of("module libtmux::blocking") is None
True
>>> client_of("impl From<libtmux::tokio::control::ControlError> for libtmux::Error")
'tokio'
"""

from __future__ import annotations

import re

FACADE = "libtmux"
CLIENTS = ("blocking", "tokio")
KINDS = frozenset(
    [
        "assoc_const",
        "assoc_type",
        "constant",
        "enum",
        "function",
        "impl",
        "module",
        "struct",
        "struct_field",
        "trait",
        "type_alias",
        "use",
        "variant",
        "proc_macro",
        "macro",
        "union",
        "primitive",
    ]
)
IMPL_TARGET = re.compile(r"libtmux(?:_core)?::[\w:]+")


def namespace(client: str) -> str:
    """The module path a client's records start with."""
    return f"{FACADE}::{client}"


def declaration_kind(line: str) -> str:
    kind = "impl" if line.startswith(("impl ", "impl<")) else line.split(" ", 1)[0]
    if kind not in KINDS:
        raise ValueError(f"unknown public inventory record: {line}")
    return kind


def declaration_path(line: str) -> str:
    kind = declaration_kind(line)
    if kind == "impl":
        if " for " not in line:
            raise ValueError(f"trait implementation has no target: {line}")
        target = line.rsplit(" for ", 1)[1]
        match = IMPL_TARGET.search(target) or IMPL_TARGET.search(line)
        if not match:
            raise ValueError(f"trait implementation has no native target: {line}")
        return match[0]
    body = line.split(" ", 1)[1].split(": ", 1)[0].split(" = ", 1)[0]
    return body.split("<", 1)[0].split(" where ", 1)[0].rstrip(":")


def client_of(line: str) -> str | None:
    """The client whose module holds a record, or `None` for the facade and core.

    A client's own module record (`module libtmux::blocking`) is the facade's:
    it is where the client is mounted, not part of what the client declares.
    An associated-type record starts with its implementation header, which names
    the owner. An implementation for a type the root re-exports from core, such
    as `impl From<libtmux::tokio::ControlError> for libtmux::Error`, belongs to
    the client its header names.
    """
    head = line.partition(" ::type ")[0]
    path = declaration_path(head)
    for client in CLIENTS:
        if path.startswith(f"{namespace(client)}::"):
            return client
    if declaration_kind(head) == "impl":
        header = head.rsplit(" for ", 1)[0]
        named = {client: header.find(f"{namespace(client)}::") for client in CLIENTS}
        found = {client: at for client, at in named.items() if at >= 0}
        if found:
            return min(found, key=lambda client: found[client])
    return None


def split(lines: list[str]) -> dict[str, list[str]]:
    """Each client's records, in inventory order."""
    result: dict[str, list[str]] = {client: [] for client in CLIENTS}
    for line in lines:
        client = client_of(line)
        if client is not None:
            result[client].append(line)
    return result


class Names:
    """Resolve public aliases of shared core types to their defining paths.

    rustdoc can print the same type as `libtmux::Error`,
    `libtmux::blocking::Error` or `libtmux::tokio::Error`.
    """

    def __init__(self, lines: list[str]) -> None:
        self.exact: dict[str, str] = {}
        self.globs: dict[str, str] = {}
        for line in lines:
            if " = " not in line or declaration_kind(line) == "impl":
                continue
            public, target = line.split(" = ", 1)
            if not target.startswith("libtmux_core::"):
                continue
            if (
                declaration_kind(line) == "use"
                and public.endswith("::*")
                and target.endswith("::*")
            ):
                self.globs[declaration_path(public).removesuffix("::*")] = target.removesuffix(
                    "::*"
                )
            else:
                self.exact[declaration_path(public)] = target
        # One pass each, longest path first so a nested alias beats its parent.
        self._exact = self._pattern(self.exact, r"(?!\w)")
        self._globs = self._pattern(self.globs, r"::(?=\w)")

    @staticmethod
    def _pattern(paths: dict[str, str], tail: str) -> re.Pattern[str] | None:
        if not paths:
            return None
        alternatives = "|".join(re.escape(path) for path in sorted(paths, key=lambda p: -len(p)))
        return re.compile(rf"(?<![\w:])({alternatives}){tail}")

    def resolve(self, line: str) -> str:
        if self._exact is not None:
            line = self._exact.sub(lambda match: self.exact[match[1]], line)
        if self._globs is not None:
            line = self._globs.sub(lambda match: self.globs[match[1]] + "::", line)
        return line

    def client(self, client: str) -> dict[str, str]:
        """The aliases a client's own module declares."""
        return {
            public: target
            for public, target in sorted(self.exact.items())
            if public.startswith(namespace(client) + "::")
        }
