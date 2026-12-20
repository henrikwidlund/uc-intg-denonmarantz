# Tasks

## 1. Script and workflows

- [x] 1.1 `tools/release.sh`: `--check-tag <tag>` (leading `v`, strict semantic version without build metadata, length rule, then exit); `::error::` lines in GitHub Actions. Checked by hand: all 31 existing tags pass; `v01.2.0`, `1.2.0`, `v1.2.0+b1`, `v1.2.0-pre..1`, `v1.2.0-01`, `v1000.2000.30000` and `v1.2` are refused with their reason.
- [x] 1.2 `.github/workflows/build.yml`: the release notes job checks out `tools/release.sh` and runs the check first.
- [x] 1.3 `.github/workflows/docker.yml`: the `check` job runs the check first.

## 2. Docs

- [x] 2.1 ADR 0052 supersedes ADR 0049; index in `docs/adr/README.md`.
- [x] 2.2 `README.md`: sections "Docker" and "Build".
- [x] 2.3 No `CHANGELOG.md` entry: users of the driver see no change.

## 3. Verification

- [x] 3.1 The checks of the project context.
- [x] 3.2 The next version tag: the step "Check the tag" passes in the release notes job and in the Docker `check` job. Then archive `docker-image-needs-changelog-section` first, then this change.
