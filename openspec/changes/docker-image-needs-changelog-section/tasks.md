# Tasks

## 1. Docker workflow

- [x] 1.1 `.github/workflows/docker.yml`: step "Check the changelog section" in the `check` job, the same check as the `release-notes` job of `build.yml`; job name "Check the tag".
- [x] 1.2 Comments in `.github/workflows/build.yml` and `tools/release.sh` name the new copy.
- [x] 1.3 `tools/release.sh`: the section check writes to the temporary file and greps the file.
- [x] 1.4 `README.md`, section "Docker": the tag needs a section in `CHANGELOG.md`.
- [x] 1.5 ADR 0049, supersedes ADR 0030; index in `docs/adr/README.md`.

## 2. Verification

- [x] 2.1 `tools/release.sh --dry-run` does not reach the check; the check is run by hand on a copy of `CHANGELOG.md` with a large section.
- [ ] 2.2 The next version tag: the `check` job of the Docker workflow shows the step "Check the changelog section" and passes.
