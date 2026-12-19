# ADR 0048 — The build reads each archive back before the upload

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted                                               |
| **Supersedes** | — (none)                                               |
| **Date**       | 2026-12-19                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `build-release-and-test-tooling`; commit `4fdec5a`; `tools/archive-check.sh`, `.github/workflows/build.yml`, [ADR 0030](0030-releases-come-from-tags-and-the-changelog.md) |

## Context

The Build & Release workflow packs the Remote package and four native archives, and a release
publishes them. A change of a packing step can leave a file out or put a wrong file in. The Remote
reads the version of the driver from `driver.json` in the archive.

## Decision

**After each archive is packed, the workflow reads it back and checks its file list** with
`tools/archive-check.sh`, so that a broken package fails the build before it is uploaded (commit
`4fdec5a`):

- The archive must hold exactly the expected files: `bin/driver`, `driver.json`, `LICENSE`,
  `THIRD-PARTY-LICENSES.md` and `version.txt` in the Remote archive; the binary, `LICENSE` and
  `THIRD-PARTY-LICENSES.md` in each native archive. A missing or an extra file fails the step.
- A `.zip` archive is also tested for read errors.
- `version` in `driver.json` of the Remote archive must be the version of the build.

Alternatives considered:

- **No check of the packed archives.** Rejected: a broken package would be uploaded and could be
  released.

## Consequences

**Positive**

- A release cannot hold an archive with a missing license file or a wrong `driver.json` version.
- A broken packing step fails in the pull request for the Remote package.

**Negative / costs**

- A new file in an archive needs a change of the expected list in `build.yml`.
- The native archives are checked only on `main` and on tags, where they are built.
