"""A crate-root type without an example is counted, and `--require-all` fails on it."""

from __future__ import annotations

import json
from pathlib import Path

import example_coverage
import pytest


def item(name: str, docs: str) -> dict:
    return {"name": name, "docs": docs, "inner": {"struct": {}}}


def write(tmp_path: Path, documented: str) -> Path:
    doc = {
        "root": 0,
        "index": {
            "0": {"inner": {"module": {"items": [1, 2]}}},
            "1": item("Server", "```\nlet x = 1;\n```"),
            "2": item("Pane", documented),
        },
    }
    path = tmp_path / "libtmux.json"
    path.write_text(json.dumps(doc), encoding="utf-8")
    return path


def test_the_count_names_the_type_without_an_example(
    tmp_path: Path, capsys: pytest.CaptureFixture
) -> None:
    assert example_coverage.main(str(write(tmp_path, "no example"))) == 0
    out = capsys.readouterr().out
    assert "1/2" in out
    assert "struct Pane" in out


def test_require_all_fails_when_a_type_has_no_example(tmp_path: Path) -> None:
    assert example_coverage.main_strict(str(write(tmp_path, "no example"))) == 1


def test_require_all_passes_when_every_type_has_one(tmp_path: Path) -> None:
    assert example_coverage.main_strict(str(write(tmp_path, "```\nlet y = 2;\n```"))) == 0


def test_hidden_json_keeps_visible_aliases_but_skips_hidden_types(
    tmp_path: Path, capsys: pytest.CaptureFixture
) -> None:
    doc = {
        "root": 0,
        "index": {
            "0": {"inner": {"module": {"items": [1, 2, 3]}}},
            "1": {"inner": {"use": {"id": 4}}},
            "2": {"inner": {"use": {"id": 5}}},
            "3": {
                "attrs": [{"other": "#[doc(hidden)]"}],
                "inner": {"module": {"items": [4, 6]}},
            },
            "4": item("VisibleSnapshot", "```\nlet y = 2;\n```"),
            "5": {**item("InternalReply", "no example"), "attrs": [{"other": "#[doc(hidden)]"}]},
            "6": item("HiddenOnlyHelper", "no example"),
        },
    }
    path = tmp_path / "hidden.json"
    path.write_text(json.dumps(doc), encoding="utf-8")
    assert example_coverage.main_strict(str(path)) == 0
    assert "1/1" in capsys.readouterr().out
    doc["index"]["4"]["docs"] = "no example"
    path.write_text(json.dumps(doc), encoding="utf-8")
    assert example_coverage.main_strict(str(path)) == 1


@pytest.mark.parametrize("fence", ["text", "json", "ignore", "ignore-aarch64"])
def test_unchecked_fences_do_not_cover_a_type(tmp_path: Path, fence: str) -> None:
    assert example_coverage.main_strict(str(write(tmp_path, f"```{fence}\nnot rust\n```"))) == 1


def test_reexport_is_checked_in_the_defining_crate(
    tmp_path: Path, capsys: pytest.CaptureFixture
) -> None:
    owner = write(tmp_path, "no example")
    doc = json.loads(owner.read_text())
    doc["index"]["0"]["name"] = "owner"
    doc["paths"] = {"2": {"crate_id": 0, "path": ["owner", "inner", "Pane"], "kind": "struct"}}
    owner.rename(tmp_path / "owner.json")
    (tmp_path / "owner.json").write_text(json.dumps(doc))
    facade = {
        "root": 0,
        "index": {
            "0": {"name": "facade", "inner": {"module": {"items": [1]}}},
            "1": {"inner": {"use": {"id": 9, "name": "ObservedPane"}}},
        },
        "paths": {"9": {"crate_id": 5, "path": ["owner", "inner", "Pane"], "kind": "struct"}},
    }
    path = tmp_path / "facade.json"
    path.write_text(json.dumps(facade))
    assert example_coverage.main_strict(str(path)) == 1
    assert "ObservedPane" in capsys.readouterr().out
    doc["index"]["2"]["docs"] = "```no_run\nlet pane = inspect()?;\n```"
    (tmp_path / "owner.json").write_text(json.dumps(doc))
    assert example_coverage.main_strict(str(path)) == 0
    assert "compile-only" in capsys.readouterr().out
    (tmp_path / "owner.json").unlink()
    assert example_coverage.main_strict(str(path)) == 1


def test_nested_inventory_keeps_alias_source_and_excludes_private_modules(tmp_path: Path) -> None:
    source = write(tmp_path, "no example")
    doc = json.loads(source.read_bytes())
    doc["index"]["0"] = {"name": "reader", "inner": {"module": {"items": [3, 4]}}}
    doc["index"]["3"] = {"name": "public", "inner": {"module": {"items": [1]}}}
    doc["index"]["4"] = {
        "name": "private",
        "visibility": "crate",
        "inner": {"module": {"items": [2]}},
    }
    doc["index"]["1"]["span"] = {"filename": "src/server.rs", "begin": [20, 0]}
    source.write_text(json.dumps(doc))
    out = tmp_path / "report"
    assert example_coverage.report(str(source), True, nested=True, output=out) == 0
    assert json.loads((out / "libtmux.json").read_bytes()) == [
        {
            "public_path": "reader::public::Server",
            "kind": "struct",
            "defining_crate": "reader",
            "source": "src/server.rs:20",
            "example": "runnable",
        }
    ]


def write_modules(tmp_path: Path, documented: str) -> Path:
    """A crate root with a public driver module and a type of its own."""
    doc = {
        "root": 0,
        "index": {
            "0": {"inner": {"module": {"items": [1, 2]}}},
            "1": item("Facade", "```\nlet x = 1;\n```"),
            "2": {
                "name": "blocking",
                "visibility": "public",
                "inner": {"module": {"items": [3]}},
            },
            "3": item("Server", documented),
        },
    }
    path = tmp_path / "libtmux.json"
    path.write_text(json.dumps(doc), encoding="utf-8")
    return path


def test_a_driver_module_is_held_to_the_rule_the_crate_root_is(tmp_path: Path) -> None:
    path = write_modules(tmp_path, "no example")
    assert example_coverage.report(str(path), True) == 0
    assert example_coverage.report(str(path), True, module="blocking") == 1
    path = write_modules(tmp_path, "```\nlet y = 2;\n```")
    assert example_coverage.report(str(path), True, module="blocking") == 0


def test_the_module_report_names_the_types_it_covers(tmp_path: Path) -> None:
    found = example_coverage.pages(write_modules(tmp_path, "no example"), False, "blocking")
    assert [page.public_path for page in found.values()] == ["libtmux::blocking::Server"]


def test_a_module_that_is_not_there_fails_rather_than_passing_empty(tmp_path: Path) -> None:
    path = write_modules(tmp_path, "```\nlet y = 2;\n```")
    assert example_coverage.report(str(path), True, module="tokio") == 1
