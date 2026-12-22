# Proposal

## Why

The check "`CHANGELOG.md` has a section with text for the version of the tag" exists three times
as a copied `awk` block: in `tools/release.sh`, in the release notes job of
`.github/workflows/build.yml` and in the `check` job of `.github/workflows/docker.yml`. Copies can
drift. Then a release fails late, or a release gets empty notes. ADR 0052 lists the three copies
as a cost. The Apple TV driver on the same release flow has one check in its release script.

## What Changes

- `tools/release.sh --check-notes <tag> [<file>]` runs the checks of `--check-tag` and then checks
  the section of the tag version in `CHANGELOG.md`. It prints nothing when the section has text.
  With `<file>`, it writes the text of the section to that file.
- A missing section and a section without text have their own error texts:
  "CHANGELOG.md has no section for <version>" and "the section for <version> in CHANGELOG.md is
  empty". The workflows had the first text for both cases.
- The step "Release notes" of `.github/workflows/build.yml` and a step "Check the release notes"
  of `.github/workflows/docker.yml` call the script. The release path of the script uses the same
  shell function (`write_notes`). No workflow has a copy of the `awk` block.
- The lint job of `.github/workflows/ci.yml` gets the step "Release notes check". It runs the
  mode for the newest released section of `CHANGELOG.md`, which must pass, and for `v0.0.0-none`,
  which must fail. So a broken check shows on a pull request and not first on a tag.

Integration API messages, entity features and receiver commands: none. No change to `config.json`.
No new dependencies. Users of the driver see no change: no `CHANGELOG.md` entry.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `packaging-release`: new requirement "The release script checks the release notes of a tag";
  the requirements "Release notes come from the changelog" and "No Docker image without a
  changelog section" get a scenario for a section without text, with its error text.
- `ci-checks`: new requirement "The lint job runs the release notes check".

## Impact

- `tools/release.sh`, `.github/workflows/build.yml`, `.github/workflows/docker.yml`,
  `.github/workflows/ci.yml`.
- `README.md` (sections "Build" and "Development"), `docs/workflow.md` and `openspec/config.yaml`
  (the list of checks).
- No new ADR. ADR 0052 stays in force: both workflows and the script use the same check.
