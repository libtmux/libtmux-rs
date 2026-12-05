# release-crate

Verifies a release tag and attaches the packaged crate to its GitHub release.
The `verify` job checks dependencies and CI before `publish` packages and
uploads the crate. [`Release` workflow](../../.github/workflows/release.yml)

A release tag names one crate, `<crate>@v<version>`.

`prerequisites` checks the tag against the manifest and exits 1 if any direct
workspace dependency is absent from crates.io at the version in the checkout.
It includes normal and build dependencies, including optional and target-specific
ones. Publish any missing dependency before retrying the dependent's tag.

`trunk-ci` writes `reused=true` to `$GITHUB_OUTPUT` when `just check` finished
successfully on the exact checked-out commit in CI for a push to `master`.
The release runs its own `just check` whenever it cannot confirm that result.
The lookup needs `gh`, `GH_TOKEN` with `actions: read`, and `GITHUB_REPOSITORY`.

`target` splits the tag at its last `@v` and exits 1 unless the workspace has a
member of that name at that version, so a tag naming a version the manifest
does not carry cannot publish whatever the manifest says. It appends `package`,
`version` and `crate_file` (`target/package/<package>-<version>.crate`) to
`$GITHUB_OUTPUT`.

`registry` checks the packaged crate against the SHA-256 checksum of the
tagged version in the crates.io API. It writes `published=true` to
`$GITHUB_OUTPUT` for a match. For a version absent from the registry, it checks
the matching package changelog section before writing `published=false`.
A checksum conflict, failed lookup or missing notes for a new version stops
the job before attestation and publication. A checksum match permits
attestation and attachment of the verified archive.

After a first upload with an API token, wait for the version to appear on
crates.io and in its index, then push the tag for the same release commit. A
workflow dispatch on the tag also retries attachment after successful upload.

`attach` uploads the crate to the release of the tag and creates the release
first when it does not exist, so a retry after a partial publish finds the
release the first attempt made. A version with a `-` suffix is a semver
prerelease and gets a prerelease. It needs `gh`, `GH_TOKEN` and
`GITHUB_REPOSITORY`.

```console
$ uv run scripts/release-crate/release_crate.py \
    target \
    libtmux@v0.1.0
```

Attach a packaged crate to the release of its tag:

```console
$ uv run scripts/release-crate/release_crate.py \
    attach \
    libtmux@v0.1.0 \
    libtmux \
    0.1.0 \
    target/package/libtmux-0.1.0.crate
```

Run its tests:

```console
$ uv run --project scripts pytest scripts/release-crate
```


A new release takes its body from the matching section of the crate's
changelog. An existing release keeps its notes when the archive upload retries.
