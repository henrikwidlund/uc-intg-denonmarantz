# Proposal

## Why

A version tag without a section in `CHANGELOG.md` fails the release, but the Docker workflow still
publishes the image of that tag. Until the tag is fixed, users can pull an image of a version that
has no release and no release notes.

## What Changes

- The `check` job of `.github/workflows/docker.yml` also fails when `CHANGELOG.md` has no section
  with text for the tag. The `build` job needs the `check` job and the `merge` job needs `build`, so
  no image is pushed.
- The check is the same as the release notes step of `.github/workflows/build.yml` and the check
  in `tools/release.sh`.
- ADR 0049 supersedes ADR 0030: it keeps its decisions and adds the Docker check.

No change to the code, `config.json`, the Integration API messages or receiver commands. No new
dependencies. Pull request runs of the Docker workflow do not change: the `check` job runs only
for tags.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `packaging-release`: the requirement "Release notes come from the changelog" drops the sentence
  that the Docker workflow does not check the changelog; the new requirement "No Docker image
  without a changelog section" says that it does.

## Impact

- `.github/workflows/docker.yml`: one new step in the `check` job, new job name.
- Comments in `.github/workflows/build.yml` and `tools/release.sh` name the new copy of the check.
- `tools/release.sh` writes the section to its temporary file and checks the file, as both
  workflows do.
- `README.md`, section "Docker", names the changelog section as a condition.
- No `CHANGELOG.md` entry: users of a release do not notice it.
