# ADR 0063 — A release and the Docker image tags need a passed CI run of the tag commit

|                |                                                        |
| -------------- | ------------------------------------------------------ |
| **Status**     | Accepted, supersedes part of ADR 0052                  |
| **Supersedes** | [ADR 0052](0052-releases-and-docker-images-need-a-valid-tag-and-a-changelog-section.md), only in item 1 that a valid pushed version tag is enough to make the release and to tag the image: this ADR adds one more condition |
| **Date**       | 2026-12-23                                             |
| **Deciders**   | uc-intg-denonmarantz maintainers                       |
| **Related**    | change `cross-repo-compare-13`; `.github/workflows/build.yml` (job `release`), `.github/workflows/docker.yml` (job `merge`), `.github/workflows/ci.yml`, `tools/release.sh`; [ADR 0033](0033-ci-runs-on-every-release-target-with-time-limits.md), [ADR 0047](0047-ci-and-the-build-both-run-on-main.md) |

## Context

A release could go out with code that fails its tests. `tools/release.sh` pushes the release
commit and the version tag in one push. The tag starts the Build & Release workflow and the
Docker workflow. Both build the driver, but they run no tests. The tests run in the CI workflow,
which starts from the push to `main` at the same time (ADR 0047). Nothing made the release wait
for CI or look at its result.

ADR 0052 lists what a tag needs to make a release: a valid version, a commit on `main` and a
changelog section. A passed test run was not in the list.

## Decision

**A release is made public, and a Docker image gets its tags, only after the CI run of the tag
commit ended with success.**

- The job that makes the release (`release` in `.github/workflows/build.yml`) and the job that
  gives the Docker image its tags (`merge` in `.github/workflows/docker.yml`) both start with
  the same check step.
- The step looks for the CI run of the push to `main` whose last commit is the tag commit.
- The CI run can still be in progress, because the commit and the tag are pushed together. The
  step asks every 30 seconds, at most 40 times (20 minutes). A read of the run that fails, for
  example for a network error, is tried again and does not end the step.
- The job goes on only when the run ended with success. It fails when the run ended with
  another result, when no such run exists, or when the run is not done after 20 minutes.
- The check is written in both workflows. It is not in `tools/release.sh`.

This adds one condition to item 1 of ADR 0052. All other rules of ADR 0052 stay in force.

Alternatives considered:

- **Run the tests inside the release workflows.** Rejected: the same tests would run twice for
  each tag, and the release would take longer.
- **Let `tools/release.sh` wait for CI before it pushes the tag.** Rejected: the script pushes the
  commit and the tag in one atomic push, and this stays. A tag that is pushed by hand would also
  skip a check in the script.

## Consequences

**Positive**

- No release and no image tag for a commit whose CI run failed.
- The rule also holds for a tag that is pushed by hand.

**Negative / costs**

- A release waits for CI, up to 20 minutes after the builds are done.
- When CI failed for a reason that is not in the code, the maintainer runs the failed CI run
  again and then the failed job. A code fix needs a new tag. The failed job needs the files of
  the first run: the image digests are kept one day and the archives three days. After that the
  whole workflow must run again.
- The tag commit must be the last commit of a push to `main`. A tag on an older commit of a push
  has no CI run and makes no release.
- Work from before the check stays when CI fails. The archives are already attested. The images
  of each platform are already pushed to the registry by digest, without a tag. Neither gets a
  release or a tag.
- The check exists in two workflows that must stay the same.
- The check was not yet run for a real tag. The next version tag is its first real proof.
