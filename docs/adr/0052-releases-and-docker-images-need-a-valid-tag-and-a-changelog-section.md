# ADR 0052 — Releases and Docker images need a valid tag and a changelog section

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes ADR 0049                          |
| **Supersedes** | [ADR 0049](0049-releases-and-docker-images-need-a-changelog-section.md) |
| **Date**       | 2026-12-20                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `release-tag-check`; `.github/workflows/docker.yml`, `.github/workflows/build.yml`, `tools/release.sh`; [ADR 0046](0046-the-dev-version-fits-20-characters.md), [ADR 0048](0048-the-build-reads-each-archive-back-before-the-upload.md) |

## Context

A release holds the Remote package, four native archives and, through a second workflow, a Docker
image. The repository uses immutable releases: a published release takes no new files.

ADR 0049 made both workflows check the changelog section of a tag. Only `tools/release.sh` checked
the format and the length of a version. A tag pushed by hand skipped these checks: a malformed
tag could start the release and the Docker build, and a tag longer than the rule of ADR 0046
breaks the version of every later build on `main`.

## Decision

1. **A pushed version tag makes the release when it is a semantic version with a leading `v`,
   without build metadata** (`v1.2.0`, `v1.2.0-pre01`), and short enough for ADR 0046. The tag
   commit must be on `main`. A tag with `-` is a pre-release. Both workflows check the tag first
   with `tools/release.sh --check-tag`, so the rules are in one place; a bad tag stops the
   release and the image.
2. **The release notes are the section of the tag in `CHANGELOG.md`.** When the section is
   missing or empty, the release fails before any build of Build & Release, and the Docker
   workflow fails before it builds or pushes an image. Both workflows and `tools/release.sh` use
   the same check.
3. **The release is a draft until all files are uploaded**, then the workflow publishes it.
4. **`tools/release.sh` does the local steps**: it moves `[Unreleased]` to the version, opens the
   editor, commits, tags, and pushes after a `y`. It refuses versions that are not valid or too
   long for the dev versions of ADR 0046.

Alternatives considered:

- **Publish the release in the GitHub release page.** Rejected: with immutable releases the
  workflow cannot add the files after that.
- **Let the release action publish and then upload.** Rejected: it publishes before the upload.
- **Start the Docker workflow from the Build & Release workflow.** Rejected: the image would also
  wait for all builds, which is more than the changelog check needs.
- **The tag check of the Android TV driver** (a hash file, a check that the tag matches
  `Cargo.toml`, a release that is never "Latest", generated notes). Rejected: the release flow
  already reads each archive back (ADR 0048) and takes its notes from the changelog. The Apple TV
  driver made the same choice.

## Consequences

**Positive**

- A release always has notes, all files, a valid version and a commit on `main`.
- An image is pushed only for a valid tag that has release notes.
- A failed release job can run again on the same draft.

**Negative / costs**

- The changelog section must be written before the tag is pushed.
- The changelog check exists in three places that must stay the same.
- A bad tag must be deleted by hand: while it exists, builds of later commits on `main` can fail.
- An image can still be pushed for a tag whose release fails for another reason, for example a
  failed build.
