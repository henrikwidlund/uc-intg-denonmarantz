# ADR 0030 — Releases come from tags and the changelog

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commits `0b9ef27`, `cdc6da8`, `140b708`, `1431c18`; `tools/release.sh`; [ADR 0046](0046-the-dev-version-fits-20-characters.md), [ADR 0048](0048-the-build-reads-each-archive-back-before-the-upload.md) |

## Context

A release holds the Remote package, four native archives and, through a second workflow, a Docker
image. The repository uses immutable releases: a published release takes no new files.

## Decision

1. **A pushed version tag (`v<major>.<minor>.<patch>`, optional suffix) makes the release.** The
   tag commit must be on `main`. A tag with `-` is a pre-release.
2. **The release notes are the section of the tag in `CHANGELOG.md`.** A job checks it first and
   fails the release before any build of Build & Release when the section is missing or empty.
   The Docker workflow does not check the changelog: it still publishes the image of the tag.
3. **The release is a draft until all files are uploaded**, then the workflow publishes it.
4. **`tools/release.sh` does the local steps**: it moves `[Unreleased]` to the version, opens the
   editor, commits, tags, and pushes after a `y`. It refuses versions that are too long for the
   dev versions of ADR 0046.

Alternatives considered:

- **Publish the release in the GitHub release page.** Rejected: with immutable releases the
  workflow cannot add the files after that.
- **Let the release action publish and then upload.** Rejected: it publishes before the upload.

## Consequences

**Positive**

- A release always has notes, all files and a commit on `main`.
- A failed release job can run again on the same draft.

**Negative / costs**

- The changelog section must be written before the tag is pushed.
