## MODIFIED Requirements

### Requirement: Release notes come from the changelog
The notes of a release SHALL be the section of the tag version in `CHANGELOG.md`, without the
link lines at the end of the file. When that section is missing or has no text, the release
SHALL fail before any build of the Build & Release workflow starts.

#### Scenario: A tag without a changelog section
- **WHEN** a maintainer pushes `v1.3.0` and `CHANGELOG.md` has no `## [1.3.0]` section with text
- **THEN** the release notes job fails with "CHANGELOG.md has no section for 1.3.0" and no release
  is made

## ADDED Requirements

### Requirement: No Docker image without a changelog section
When the section of the tag version in `CHANGELOG.md` is missing or has no text, the Docker
workflow SHALL fail before it builds or pushes an image of the tag.

#### Scenario: No Docker image for a tag without a changelog section
- **WHEN** a maintainer pushes `v1.3.0` and `CHANGELOG.md` has no `## [1.3.0]` section with text
- **THEN** the `check` job of the Docker workflow fails with "CHANGELOG.md has no section for
  1.3.0" and no image is pushed
