"""The format ledger gate must report a released field missing from its inventory."""

from pathlib import Path

import format_coverage
import pytest


def test_a_field_added_to_the_catalogue_must_appear_in_the_ledger(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    catalog = tmp_path / "catalog.rs"
    ledger = tmp_path / "ledger.txt"
    catalog.write_text('(PANE_ID, pane_id, "pane_id", Bytes)\n')
    ledger.write_text("")
    monkeypatch.setattr(format_coverage, "CATALOG", catalog)
    monkeypatch.setattr(format_coverage, "LEDGER", ledger)
    assert format_coverage.check() == 1
    assert "pane_id: in the catalog, absent from the ledger" in capsys.readouterr().err
    ledger.write_text("pane_id catalogued\n")
    assert format_coverage.check() == 0
