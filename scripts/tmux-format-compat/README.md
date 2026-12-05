# tmux-format-compat

Builds each pinned tmux release from source and runs the workspace against it.
tmux's output and error wording change between releases, so a lane proves
either that the whole workspace passes on a release, or that the crate refuses
one it does not support before any command reaches it.

| File | What it does |
| --- | --- |
| `tmux_format_compat.py` | The run: preflight, then one supervised worker that builds and tests each lane. |
| `compat_lanes.py` | Reads `.github/ci-matrix.txt`, selects lanes, orders the builds a lane needs and resolves a ref the manifest does not hold. |
| `tmux_format_compat_supervisor.py` | Contains every process the worker starts, on Linux with pidfd, and removes the build directory under `/tmp` afterwards. |
| `tests/` | The lane tests, a whole run against a stand-in tmux and `cargo`, and the supervisor cases. |

The manifest pins each lane by the commit its tag must name, and the build
checks the tag is annotated, peels to that commit and that the installed
binary reports the lane's version. A lane the manifest does not hold, named in
`LIBTMUX_COMPAT_LANES`, is resolved to a commit and built as a development
build. The `compat` CI job takes its lanes from `scripts/ci-plan`.
The bridge uses [libtmux/setup-tmux](https://github.com/libtmux/setup-tmux)
to install its minimum daemon. For a Git build the action reports the resolved
commit and the installed binary path. The compatibility harness checks each
annotated tag against the manifest and uses the checked-out source tree for
the `format-catalog` lane.

The 3.8 lane also builds 3.3a. It checks discovery with different client and
daemon versions, checks mutation admission after socket replacement, and
compares the MCP report with the native decisions.

`just compat` runs it. It is slow, builds every lane it is given and needs
Linux, a `C.UTF-8` locale and `uv`.

```console
$ LIBTMUX_COMPAT_LANES="3.3a 3.8" just compat
```

Run its tests. The supervisor cases kill, stop and fork processes, so each runs
in a process of its own:

```console
$ uv run --project scripts pytest scripts/tmux-format-compat
```
