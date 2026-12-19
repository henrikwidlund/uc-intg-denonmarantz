# ADR 0047 — CI and the build both run on main

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `2967906`; `.github/workflows/ci.yml`, `.github/workflows/build.yml`, [ADR 0033](0033-ci-runs-on-every-release-target-with-time-limits.md) |

## Context

Two workflows build the driver. CI runs the checks and the tests. Build & Release makes the
Remote package and the native release builds, and on a tag it makes the release. A tag build is
faster when it can use a build cache, and GitHub Actions lets a tag run use the cache saved on
`main`.

## Decision

**CI and Build & Release stay two workflows, and both run on each push to `main`.** CI runs the
checks and the tests. Build & Release makes the Remote package and the native release builds on
`main`, and saves the build cache that tag builds use. Its release jobs run only for version tags
(`v<major>.<minor>.<patch>`, optional suffix).

Alternatives considered:

- **One workflow for checks and builds.** Rejected: the two serve different purposes.
- **Native builds only on tags.** Rejected: a tag build would have no cache and take longer.

## Consequences

**Positive**

- Each push to `main` gives a Remote package to test.
- Tag builds use the cache of `main`.

**Negative / costs**

- Each push to `main` runs two workflows and uses more runner time.
