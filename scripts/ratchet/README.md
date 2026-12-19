# ratchet

Holds the numbers in [`ratchets.toml`](../../ratchets.toml) at their bars. A
number is something a reviewer would otherwise have to count: variants of
`libtmux::Error`, the longest Rust block in the README, `#[doc(hidden)]` items.
The script fails when one is worse than its bar. It also fails when one is
better and the bar has not moved, so the file always says what the tree has
reached.

`just ratchet` runs it, and so does `just check`.

```console
$ uv run scripts/ratchet/ratchet.py
```

After a change that improves a number, record it and commit the file with the
change:

```console
$ uv run scripts/ratchet/ratchet.py --tighten
```

`--tighten` only moves a bar towards its goal. A number that got worse still
fails, and its bar is left alone.

## Adding a ratchet

Add a `[ratchet.<name>]` table with a comment saying why the number matters.

| Key | Meaning |
| --- | --- |
| `measure` | `lines-matching`, `longest-fence`, `longest-file` or `command` |
| `direction` | `down` or `up`: which way is better |
| `bar` | The value the tree has reached |
| `goal` | The value that ends the work |
| `paths` | Globs from the repository root; one that matches nothing is refused |
| `exclude` | Globs removed from `paths` |
| `pattern` | For `lines-matching`: a Python regular expression, searched per line. For `command`: one group that names the integer in the output |
| `language` | For `longest-fence`: the fence's info string, `rust` by default |
| `command` | For `command`: an argument list; the last integer it prints is the reading |
| `on-request` | `true` for a ratchet that needs a tool or a long build; measured only when `--only` names it |

Then show that it can fail. Make the tree one worse than the bar, run the
script and see exit status 1 with the ratchet named, and undo the change. A
ratchet nobody has seen fail is not yet evidence.

Run the script's own tests, which break a small tree one way at a time:

```console
$ uv run --project scripts pytest scripts/ratchet
```
