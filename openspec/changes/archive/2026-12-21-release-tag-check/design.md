# Design

## Context

Current State Analysis, measured at commit `2c39112` (`main`):

- `tools/release.sh:29-32` checks the version with `^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$`:
  it takes leading zeros and empty pre-release parts (`1.2.0-a..b`). `:33-39` refuses a version
  longer than 14 characters (stable) or 15 characters (pre-release), ADR 0046. `die` writes
  `error:` lines only.
- `.github/workflows/build.yml:32-83`: the `release-notes` job checks out only `CHANGELOG.md`
  (sparse checkout), checks that the tag commit is on `main` and the changelog section. It does
  not check the tag format or length.
- `.github/workflows/docker.yml:24-64`: the `check` job ("Check the tag") checks the commit and the
  changelog section; the `build` job has `needs: [check]` with `!failure() && !cancelled()`
  (`:69-70`), so a failed check stops the image.
- 31 version tags exist; all pass the new pattern and the length rule.
- The change `docker-image-needs-changelog-section` (ADR 0049) is merged but not archived; its
  task 2.2 waits for the next tag run.

## Goals / Non-Goals

**Goals:**

- A tag pushed by hand gets the same format and length checks as one made by
  `tools/release.sh`, before any build or image.
- The rules live in one place.

**Non-Goals:**

- The other checks of the Android TV driver (a hash file, a tag that must match `Cargo.toml`,
  a release that is never "Latest", generated notes): ADR 0052 says why.
- One source for the dev version code in `build.yml` ("Set the version").

## Decisions

1. **The workflows call `tools/release.sh --check-tag`.** One pattern and one length rule for the
   script and both workflows. The check mode runs no git command and reads no file, so the
   sparse checkout of the release notes job needs only the script.
   - Alternative: copy the pattern into both workflows. Rejected: three copies to keep the same.
2. **Strict semantic versioning without build metadata.** No leading zeros, no empty parts, no
   `+build`. Every existing tag passes.
3. **`::error::` only in GitHub Actions** (`GITHUB_ACTIONS=true`); a local run keeps `error:`.

## Risks / Trade-offs

Failure Mode Analysis (packaging and release):

- [A bad tag is pushed] → the release notes job and the Docker check fail before any build;
  nothing is released and no image is pushed. The tag must be deleted by hand: while it exists,
  `git describe` of later builds on `main` can give a version that is too long.
- [The sparse checkout misses the script] → the step fails with "No such file"; the release
  stops, nothing is published.

Bounds: none new; the length rule of ADR 0046 stays (14 or 15 characters).

## Migration Plan

Nothing to migrate. Verification target: the script by hand with all existing tags and with bad
tags (leading zero, build metadata, empty part, no `v`, too long), locally and with
`GITHUB_ACTIONS=true`; the workflows on the next version tag.

## Open Questions

None.
