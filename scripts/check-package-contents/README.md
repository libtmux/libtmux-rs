# check-package-contents

Verifies what the seven published crates contain, from `cargo package --list`.
It fails when:

- a file a crate's front page or tests depend on does not ship;
- a sandbox test ships, since a package has no `.cargo/config.toml` and so no
  runner for it to assert;
- a shipped document tells a reader to depend on a version other than the one
  in this tree, or a relative link in one points at a file that does not ship;
- a prerelease dependency example omits the exact pin, or its Cargo install
  command omits `--locked` and can resolve dependencies above the Rust floor;
- `libtmux` carries macro source, `libtmux-macros` depends on `libtmux`, or
  `libtmux` without its default features depends on an optional crate.

It reports every problem, not the first. `just package` runs it with `--build`,
which packages the seven crates into a fresh target directory first, and so does
`just check` in CI. Cargo treats staged registry versions as immutable, so a
fresh target keeps a same-version edit from reusing source an earlier run
extracted.

```console
$ uv run scripts/check-package-contents/check_package_contents.py \
    --build
```

Run its tests, which build small trees and break each rule:

```console
$ uv run --project scripts pytest scripts/check-package-contents
```

## Installed clients

`installed_clients.py` builds external consumers from the seven packaged
archives. It requires exact sibling versions and checks that every native
dependency resolves to its extracted archive. The pure, blocking,
blocking-control, Tokio and mixed configurations each run separately.
The blocking readers compile and run the programs copied from the native
client and facade READMEs. The facade lanes copy the inspection and
interactive CLI programs verbatim from the packaged Markdown and compare them
with the repository README. The inspection runs on a borrowed daemon and
checks that the same daemon and sessions survive. The interactive CLI test
runs with the default features and with `control-mode`. The query and native
workflow lanes use the program shown by Rustdoc with the corresponding
features enabled. The report retains each program's digest and checks its
stdout and owned-endpoint cleanup.

The ordinary Tokio consumer comes from its archived README and lists the
sessions at a supplied endpoint. Its fixture is built in a separate Cargo
project. Resolved feature trees must keep `test-support` out of every public
reader, including the mixed consumer.

Seven Tokio programs use the manifest for replaying a documented source
revision and the programs in the Tokio archive. The proof records each
program's digest, stdout bytes and cleanup result for comparison with the
examples copied from the documentation's HTML and Markdown.

The workspace README and library guide each supply their own dependency
block. The gate compiles their four programs using those blocks and the
staged archives. Both previews run with tmux execution forbidden. The freeze
and build examples use `Server::new()` with a private default socket. The
recorder checks that their daemons have stopped when the programs return.
The report records stdout, cleanup, declared dependencies and the digests
of each page, manifest and program.

The mixed program is copied from the facade archive. The pinned bare
recorder from `libtmux/docs` verifies its raw stdout against native captures
of the same pane and generation. The caller creates and retires the fixture;
the reader removes only its own verified session. The proof checks the
borrowed session identities before and after the reader. Separate runs
exercise a name conflict, a failing creation hook, a failed read, and
independent read and cleanup failures. The report retains those outcomes,
the resolved reader features and the source invocation's digest.

Both apps are installed from their archives with an explicit Cargo registry
patch configuration. On a library-owned fixture, the installed
`tmux-workspace` emits a JSON load result and the installed `tmux-mcp` serves
JSON-RPC over stdio, inspects that workspace and captures its keeper pane.
It links that pane's window into the workspace, saves the listed placement,
withdraws it and requires `select_window` to refuse the saved reference. The
surviving link and session focus must stay unchanged. The MCP process enables
`select_window` alongside `inspect`; kill tools stay disabled.
The app protocol transcript and native pane witness are recorded separately.

The `native-clients` CI job checks out the recorder at the revision named by
`RECORDER_REVISION`, then retains `proof.json`, the original archives and
recorder output in the `native-clients-<source SHA>` artefact. The report
includes source, archive, program, recorder and installed-binary hashes.
The external fixture uses the native blocking TestServer in a Tokio-free
feature graph. Its manifest, lockfile, source and dependency/feature records
are retained beside the proof. Two additional native workflows compile the
exact README programs from the blocking crate and facade archives, then
exercise typed window creation, waits, marked plans and guarded cleanup.
The direct blocking query example runs with default features. Its output
must identify one active pane out of two and find the session containing
the named window.
The archive gate also copies each fixture example and its dev-dependencies
from the facade, blocking and Tokio READMEs and runs it against tmux.

Start from a clean checkout. The app installs keep the external versions and
checksums from each archived `Cargo.lock`. The MCP check reads its advertised
capabilities, requires conservative whole-call hints on both discovery
surfaces, and checks that their direct capability axes agree. It calls a
disabled tool to verify its retry evidence.

With that exact docs revision checked out beside this repository:

```console
$ uv run scripts/check-package-contents/installed_clients.py \
    --recorder ../docs/scripts/example_tmux_sandbox.py \
    --output-dir artifacts/native-clients
```

The script creates a fresh Cargo target for every run. Its unit tests use
small archives and pipes and do not build Rust packages.
