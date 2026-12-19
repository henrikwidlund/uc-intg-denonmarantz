# ADR 0049 — Releases and Docker images need a changelog section

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes ADR 0030                          |
| **Supersedes** | [ADR 0030](0030-releases-come-from-tags-and-the-changelog.md) |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `docker-image-needs-changelog-section`; `.github/workflows/docker.yml`, `.github/workflows/build.yml`, `tools/release.sh`; [ADR 0046](0046-the-dev-version-fits-20-characters.md), [ADR 0048](0048-the-build-reads-each-archive-back-before-the-upload.md) |

## Context

A release holds the Remote package, four native archives and, through a second workflow, a Docker
image. The repository uses immutable releases: a published release takes no new files.

ADR 0030 let the Docker workflow publish the image of a tag without a changelog section. Then
users can pull an image of a version that has no release and no release notes.

## Decision

1. **A pushed version tag (`v<major>.<minor>.<patch>`, optional suffix) makes the release.** The
   tag commit must be on `main`. A tag with `-` is a pre-release.
2. **The release notes are the section of the tag in `CHANGELOG.md`.** When the section is
   missing or empty, the release fails before any build of Build & Release, and the Docker
   workflow fails before it builds or pushes an image. Both workflows and `tools/release.sh` use
   the same check.
3. **The release is a draft until all files are uploaded**, then the workflow publishes it.
4. **`tools/release.sh` does the local steps**: it moves `[Unreleased]` to the version, opens the
   editor, commits, tags, and pushes after a `y`. It refuses versions that are too long for the
   dev versions of ADR 0046.

Alternatives considered:

- **Publish the release in the GitHub release page.** Rejected: with immutable releases the
  workflow cannot add the files after that.
- **Let the release action publish and then upload.** Rejected: it publishes before the upload.
- **Start the Docker workflow from the Build & Release workflow.** Rejected: the image would also
  wait for all builds, which is more than the changelog check needs.

## Consequences

**Positive**

- A release always has notes, all files and a commit on `main`.
- An image is pushed only for a tag that has release notes.
- A failed release job can run again on the same draft.

**Negative / costs**

- The changelog section must be written before the tag is pushed.
- The check exists in three places that must stay the same.
- An image can still be pushed for a tag whose release fails for another reason, for example a
  failed build.
