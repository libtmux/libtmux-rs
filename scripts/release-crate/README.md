# release-crate

The [Release workflow](../../.github/workflows/release.yml) accepts
`<crate>@v<version>` for one crate or `workspace@v<version>` for the whole
workspace. Run these commands from the tagged checkout.

`plan` verifies the requested versions and dependency order. After verification,
the workflow runs `stage` to package the crates, `publish` to upload any missing
versions, and `release` to ensure each crate has a tag and a GitHub release.

A new release opens with the introduction from the matching section of
[CHANGELOG.md](../../CHANGELOG.md), up to the first subsection. A workspace
release uses the workspace version to find that introduction, even when
`tmux-mcp` has its own version. A single-crate release prefers the heading
that names the crate. If the introduction is missing, the notes still link
to the changelog at the crate tag. Retrying only replaces the archive.

## Single-crate commands

`target` splits the tag at its last `@v` and exits 1 unless the workspace has a
member of that name at that version, so a tag naming a version the manifest
does not carry cannot publish whatever the manifest says. It appends `package`,
`version` and `crate_file` (`target/package/<package>-<version>.crate`) to
`$GITHUB_OUTPUT`.

`registry` checks the packaged crate against the SHA-256 checksum of the
tagged version in the crates.io API. It writes `published=true` to
`$GITHUB_OUTPUT` for a match and `published=false` when the version is absent.
A checksum conflict or a failed lookup stops the job. On a match, the
workflow proceeds to attestation and attachment with the verified archive.

After a first upload with an API token, wait for the version to appear on
crates.io and in its index, then push the tag for the same release commit. A
workflow dispatch on the tag also retries attachment after successful upload.

`attach` uploads the archive to the release, creating the release if
needed. A version with a `-` suffix gets the prerelease flag. The command
requires `gh`, `GH_TOKEN` and `GITHUB_REPOSITORY`.

```console
$ uv run scripts/release-crate/release_crate.py \
    target \
    libtmux@v0.1.0
```

To attach a packaged crate, pass its tag, name, version and archive path.

```console
$ uv run scripts/release-crate/release_crate.py \
    attach \
    libtmux@v0.1.0 \
    libtmux \
    0.1.0 \
    target/package/libtmux-0.1.0.crate
```

## Tests

```console
$ uv run --project scripts pytest scripts/release-crate
```
