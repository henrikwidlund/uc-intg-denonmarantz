# ADR 0046 — The dev version fits 20 characters

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `5220527`; `.github/workflows/build.yml`, `tools/release.sh`, [ADR 0030](0030-releases-come-from-tags-and-the-changelog.md) |

## Context

Each build of the Remote package that is not a tag build gets a dev version, so a maintainer can
install it on a Remote and test it. The Remote does not accept a driver version longer than 20
characters. The `git describe` version of a dev build, for example `0.0.9-pre01-2-g84959f4`, has
22.

## Decision

**A dev version has at most 20 characters without the leading `v`**, as `driver.json` holds it:

- `<tag>g<hash>` after a pre-release tag and `<tag>-g<hash>` after a stable tag, with the hash cut
  to fit. A tagged commit gets the tag.
- The build fails when fewer than 4 hash characters fit.
- **`tools/release.sh` refuses a release version longer than 14 characters (stable) or 15
  characters (pre-release)**, so the dev builds after a release always fit.

Alternatives considered:

- **The plain `git describe` version.** Rejected: too long for the Remote.

## Consequences

**Positive**

- Every dev build of the Remote package can be installed on a Remote.
- The version shows the tag and the commit of the build.

**Negative / costs**

- Long version names are not possible.
- The hash in a dev version can be shorter than the usual short hash of git.
