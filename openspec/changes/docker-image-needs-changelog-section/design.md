# Design

## Context

Current State Analysis, measured at commit `9d1b783` (`main`):

- `.github/workflows/docker.yml` runs on version tags and on pull requests against `main`. Its
  `check` job (`docker.yml:24-47`) runs only for tags and fails when the tag commit is not on
  `main`. The `build` job needs `check`; the `merge` job needs `build` and pushes the
  multi-platform image.
- `.github/workflows/build.yml`, step "Release notes" (`build.yml:58-75`): an `awk` script takes
  the section of the tag from `CHANGELOG.md` and the job fails with "CHANGELOG.md has no section
  for <version>" when it has no text (see `packaging-release`, "Release notes come from the
  changelog").
- `tools/release.sh` runs the same `awk` script after the editor (`tools/release.sh:211-216`) and
  stops when the section is empty.
- `README.md`, section "Docker", names the conditions for a published image.

## Goals / Non-Goals

**Goals:**

- No Docker image for a tag that has no release notes.

**Non-Goals:**

- Making the Docker workflow wait for the Build & Release workflow. A failed release for another
  reason (for example a failed build) still leaves the image of the tag.
- A shared script for the three copies of the `awk` check.

## Decisions

1. **Copy the check into the `check` job of `docker.yml`.** The job already has the full checkout
   and runs only for tags. Each copy has a comment that names the others.
   - Alternative: a script in `tools/` that all three call. Rejected for now: the
     `release-notes` job checks out only `CHANGELOG.md`, and the check is five lines.
   - Alternative: start the Docker workflow from the Build & Release workflow. Rejected: it
     changes when the image is built, which is more than this fix needs.
2. **Write the section to a file, then `grep` the file**, in all three copies. With `pipefail`,
   as in `tools/release.sh`, a pipe into `grep -q` can end `awk` with SIGPIPE when the section is
   larger than the pipe buffer, and the check then fails for a section that has text.

## Risks / Trade-offs

- The three copies can drift. The comments name each other copy, so a change of one shows the
  others.

## Migration Plan

None: no stored data or setting changes. Verification target: the Docker workflow run of the next
version tag; a pull request run skips the `check` job. No Rust code changes, so no unit tests,
`TestDriver` tests, `tools/remote-sim` or `tools/manual_test.sh` runs, and no feature flags.
