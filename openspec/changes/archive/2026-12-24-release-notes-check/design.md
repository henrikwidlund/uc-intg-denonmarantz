# Design

## Context

Current State Analysis, measured at commit `dade1bf` (`main`):

- 3 copies of one `awk` block take the section of a version from `CHANGELOG.md`, each followed by
  a `grep` for text: `tools/release.sh:235-242` (after the editor),
  `.github/workflows/build.yml:67-84` (job `release-notes`, step "Release notes", writes
  `release-notes.md` for the GitHub release) and `.github/workflows/docker.yml:55-70` (job
  `check`, step "Check the changelog section"). Comments in each place name the other two.
- Error texts: both workflows say "CHANGELOG.md has no section for <version>" for a missing
  section and for a section without text. The script says "the section for <version> is empty".
- `tools/release.sh:40-46` has the mode `--check-tag <tag>`. Both jobs run it in the step "Check
  the tag", before the step "Check that the tag commit is on main".
- The release notes job checks out only `CHANGELOG.md` and `tools/release.sh` (sparse checkout,
  `build.yml:48-51`). The Docker `check` job checks out the whole repository.
- No CI job runs `tools/release.sh`: the workflows call it only on a version tag. The lint job of
  `.github/workflows/ci.yml` runs the other script checks (`ci.yml:36-47`) on a checkout without
  tags and with a history of 1 commit.
- 33 version tags exist. 19 have a section in `CHANGELOG.md`; the 14 tags `v0.0.1-pre01` to
  `v0.0.1-pre14` have none.

## Goals / Non-Goals

**Goals:**

- One place for the code that takes the notes of a version from `CHANGELOG.md` and checks them.
- The same text in the GitHub release as before.
- A broken check shows on a pull request.

**Non-Goals:**

- A change of the tag check, of the check that the tag commit is on `main`, or of the release
  steps of the script.
- An option for another changelog path.

## Decisions

1. **One shell function `write_notes` in `tools/release.sh`.** It writes the section to a file
   and stops when the section is missing or has no text. The mode `--check-notes` and the release
   path of the script call it. The `awk` program is the one of the three copies, with one more
   rule: it ends with status 3 when it finds no heading for the version, so the script can tell a
   missing section from an empty one.
   - Alternative: a second script for the check. Rejected: the tag check is already a mode of
     `tools/release.sh`, and the release path needs the same function.
2. **`--check-notes` runs the checks of `--check-tag` first**, with the same code: the mode only
   goes on where `--check-tag` ends.
3. **The step "Check the tag" stays in both jobs.** The step "Release notes" repeats its checks,
   but the first step gives a bad tag its own error before the check that the tag commit is on
   `main`, and the living spec names the step. The repeat costs no measurable time.
4. **Two error texts.** A missing section keeps the text of the workflows. A section without text
   says that it is empty, in the script and in both workflows.
5. **Without `<file>`, the notes go to a temporary file** (`mktemp`) that the script removes when
   it ends. The text check reads a file, not a pipe: a pipe into `grep -q` can end `awk` with
   SIGPIPE when the section is large (change `docker-image-needs-changelog-section`).
6. **A relative `<file>` starts at the repository root**, because the script changes to that
   folder first. The release notes job runs in the repository root, so `release-notes.md` is where
   the upload step reads it.
7. **The CI step takes the version from `CHANGELOG.md`, not from git.** The check modes run no git
   command, so the checkout of the lint job (no tags, 1 commit) is enough. The step reads the
   first heading `## [<number>...]`, which is the newest released section, and adds the `v`. The
   second call uses `v0.0.0-none`: a valid tag that never has a section, so the call fails in the
   notes check and not in the tag check. Its error line is not shown, so a run that passes has no
   error line on its summary page.
   - Alternative: `git describe` for the newest tag. Rejected: it needs the tags and the history.

## Risks / Trade-offs

Failure Mode Analysis (packaging and release):

- [The notes file differs from the one the old step wrote] → compared byte for byte for
  `v0.0.9-pre12`, `v0.0.9-pre11`, `v0.0.9-pre01` and `v0.0.1` with the `awk` block of
  `build.yml` at `dade1bf`: equal.
- [The script fails in the workflow for another reason, for example `CHANGELOG.md` is not in the
  checkout] → the step fails with "could not read CHANGELOG.md"; nothing is released and no image
  is pushed.
- [A tag without a section, or with an empty one] → the release notes job and the Docker `check`
  job fail before any build, as before.
- [`CHANGELOG.md` has no released section] → the CI step calls the script with the tag `v`, and
  the tag check fails. The first release must add its section in the same pull request.

Bounds: none new.

## Migration Plan

Nothing to migrate. Verification target: the script by hand, with no network and no receiver:
`--check-notes` for all 33 tags, a version without a section, a section with only blank lines in
a copy of the repository, bad tags, wrong argument counts, locally and with `GITHUB_ACTIONS=true`;
`--dry-run` in a copy of the repository; `bash -n`; the commands of the CI step, also with a copy
of the script whose check never fails (the step fails). The workflows run on the next pull
request and the next version tag.

## Open Questions

None.
