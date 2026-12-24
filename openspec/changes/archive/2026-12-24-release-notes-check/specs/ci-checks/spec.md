## ADDED Requirements

### Requirement: The lint job runs the release notes check
The lint job SHALL run `tools/release.sh --check-notes` for the tag of the newest released
section of `CHANGELOG.md` and for the tag `v0.0.0-none`, which has no section. The step SHALL
fail when the first call fails or when the second call passes. It SHALL need no git tags and no
git history.

#### Scenario: A change that breaks the check
- **WHEN** a pull request changes `tools/release.sh` so that `--check-notes` passes for a version without a section
- **THEN** the step "Release notes check" of the lint job fails

#### Scenario: A released section without text
- **WHEN** a pull request leaves the newest released section of `CHANGELOG.md` with only blank lines
- **THEN** the step "Release notes check" fails with "the section for" the version "in CHANGELOG.md is empty"
