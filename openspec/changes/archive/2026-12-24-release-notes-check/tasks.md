# Tasks

## 1. Script and workflows

- [x] 1.1 `tools/release.sh`: the function `write_notes` and the mode `--check-notes <tag> [<file>]`; the release path calls `write_notes` after the editor; usage text and header comment. Checked by hand: the notes file for `v0.0.9-pre12`, `v0.0.9-pre11`, `v0.0.9-pre01` and `v0.0.1` is byte-equal with the output of the `awk` block of `build.yml` at `dade1bf`; a version without a section, a section with only blank lines (in a copy of the repository) and bad tags are refused with their text; `bash -n` passes.
- [x] 1.2 `.github/workflows/build.yml`: the step "Release notes" calls `tools/release.sh --check-notes "$TAG" release-notes.md`. The step "Check the tag" stays.
- [x] 1.3 `.github/workflows/docker.yml`: the step "Check the release notes" of the `check` job calls `tools/release.sh --check-notes "$TAG"`.
- [x] 1.4 `.github/workflows/ci.yml`: the step "Release notes check" of the lint job. Checked by hand: its commands pass, and they fail with a copy of the script whose check never fails.

## 2. Docs

- [x] 2.1 `README.md`, sections "Build" and "Development"; `docs/workflow.md` and `openspec/config.yaml` (the list of checks).
- [x] 2.2 No `CHANGELOG.md` entry: users of the driver see no change. No new ADR.

## 3. Verification

- [x] 3.1 `npx @fission-ai/openspec@2.4.1 validate --changes --strict`. No Rust code changes, so the Rust checks of the project context do not apply.
- [x] 3.2 CI on `main`: the step "Release notes check" passes.
- [x] 3.3 The next version tag: the step "Release notes" passes and the GitHub release has the section text; the step "Check the release notes" of the Docker `check` job passes.
