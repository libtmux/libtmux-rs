# ci-plan

Plans the tmux lanes of the `CI` workflow from
[`.github/ci-matrix.txt`](../../.github/ci-matrix.txt), and checks that every
job the plan put in scope passed. No planner is shared between the ports, so
this one is this repository's own.

The `plan` job runs it first, and the `compat` job takes its matrix from the
output. The `required` job runs `verify` last, so a job the plan left out of
scope may be skipped and any other must have succeeded.

| Event | Lanes |
| --- | --- |
| Push, ordinary pull request, lowest open request or tip of a stack | First and last supported releases |
| Middle request in a stack | Both releases when the change needs tmux |
| Weekly schedule, or a dispatch with `scope=full` | Every lane in the manifest, and the `fuzz` and `bench` jobs |
| Dispatch with `scope=custom` | The `tmux-ref` list: versions, tags, branches or commits |

For a [GitHub stack](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/optimizing-ci-for-stacked-pull-requests),
the lowest open request targets the stack base. Its position can exceed
one after an earlier merge. The tip has the last position. A branch based
on another topic without stack metadata gets the ordinary plan.

For a middle request, the planner checks that the merge parents match
the event's base and head. It compares the merge with its first parent
and counts both paths of a rename. Missing history, an empty diff or
an unknown path keeps all the usual checks.

- Every request runs workspace verification and the native clients.
  The docs workflow checks the rendered guides against readers built
  from the same revision.
- A change to a decoder keeps both tmux versions, the public API check
  and the workspace Python bridge. A Rust test under `tmux-workspace/tests`
  keeps the versions and the bridge.
- A change confined to the repository README or the private `mcp-swap`
  source skips those three jobs. The plan summary names the skipped jobs.
  The required check rejects a failure or cancellation even on that list.

A dispatch reads `INPUT_SCOPE`, `INPUT_TMUX_REF`, `INPUT_RUST_TOOLCHAIN`,
`INPUT_OS` and `INPUT_TMATE`. Any other event ignores them.

Plan a pull request from the checked-in manifest:

```console
$ GITHUB_EVENT_NAME=pull_request uv run scripts/ci-plan/ci_plan.py
```

Check a `needs` result the way the `required` job does:

```console
$ NEEDS_JSON='{"plan":{"result":"success"}}' \
    uv run scripts/ci-plan/ci_plan.py verify
```

Run its tests, which include the checks that hold the workflows to the plan:

```console
$ uv run --project scripts pytest scripts/ci-plan
```
