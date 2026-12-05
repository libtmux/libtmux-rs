"""The generator must either resolve both native bounds or stop with the unknown name."""

import subprocess
import sys
from pathlib import Path


def test_unknown_native_bound_stops_generation(tmp_path: Path) -> None:
    table = tmp_path / "options-table.c"
    table.write_text(
        '{ .name = "minimum-test",\n.type = OPTIONS_TABLE_NUMBER,\n.scope = OPTIONS_TABLE_SERVER,\n.minimum = 0,\n.maximum = TEST_MAX,\n}\n'
    )
    script = Path(__file__).resolve().parents[1] / "generate_option_schema.py"
    command = [sys.executable, str(script), str(table)]
    rejected = subprocess.run(command, capture_output=True, text=True, check=False)
    assert rejected.returncode != 0
    assert "cannot resolve the bound 'TEST_MAX'" in rejected.stderr
    (tmp_path / "tmux.h").write_text("#define TEST_MAX 9\n")
    accepted = subprocess.run(command, capture_output=True, text=True, check=True)
    assert ".with_range(0, 9)" in accepted.stdout
