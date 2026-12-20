# Proposal

## Why

Only `tools/release.sh` checks the format and the length of a version. A tag pushed by hand skips
these checks: a malformed tag can start the release and the Docker build, and a tag longer than
the length rule (ADR 0046) breaks the version of every later build on `main`. The Apple TV driver
on the same release flow added the same check.

## What Changes

- `tools/release.sh --check-tag <tag>` checks a tag and changes nothing: a leading `v`, a semantic
  version without build metadata, and the length rule. A release with `tools/release.sh` uses the
  same stricter pattern.
- The release notes job of `.github/workflows/build.yml` and the `check` job of
  `.github/workflows/docker.yml` run it as their first check. The release notes job checks out
  `tools/release.sh` with `CHANGELOG.md`.
- In GitHub Actions, the errors of the script are `::error::` lines, so they show on the summary
  page of the run.
- ADR 0052 supersedes ADR 0049.

Integration API messages, entity features and receiver commands: none. No change to `config.json`.
No new dependencies. Users of the driver see no change: no `CHANGELOG.md` entry.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `packaging-release`: new requirement "A tag that is not a valid version stops the release and
  the image".

## Impact

- `tools/release.sh`, `.github/workflows/build.yml`, `.github/workflows/docker.yml`.
- `README.md` (sections "Docker" and "Build"), ADR 0052 and `docs/adr/README.md`.
- The open change `docker-image-needs-changelog-section` (ADR 0049) is archived before this one.
