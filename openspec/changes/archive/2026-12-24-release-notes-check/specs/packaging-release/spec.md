## MODIFIED Requirements

### Requirement: Release notes come from the changelog
The notes of a release SHALL be the section of the tag version in `CHANGELOG.md`, without the
link lines at the end of the file. When that section is missing or has no text, the release
SHALL fail before any build of the Build & Release workflow starts.

#### Scenario: A tag without a changelog section
- **WHEN** a maintainer pushes `v1.3.0` and `CHANGELOG.md` has no `## [1.3.0]` section
- **THEN** the release notes job fails with "CHANGELOG.md has no section for 1.3.0" and no release
  is made

#### Scenario: A tag with an empty changelog section
- **WHEN** a maintainer pushes `v1.3.0` and the `## [1.3.0]` section of `CHANGELOG.md` has only blank lines
- **THEN** the release notes job fails with "the section for 1.3.0 in CHANGELOG.md is empty" and
  no release is made

### Requirement: No Docker image without a changelog section
When the section of the tag version in `CHANGELOG.md` is missing or has no text, the Docker
workflow SHALL fail before it builds or pushes an image of the tag.

#### Scenario: No Docker image for a tag without a changelog section
- **WHEN** a maintainer pushes `v1.3.0` and `CHANGELOG.md` has no `## [1.3.0]` section
- **THEN** the `check` job of the Docker workflow fails with "CHANGELOG.md has no section for
  1.3.0" and no image is pushed

#### Scenario: No Docker image for a tag with an empty changelog section
- **WHEN** a maintainer pushes `v1.3.0` and the `## [1.3.0]` section of `CHANGELOG.md` has only blank lines
- **THEN** the `check` job of the Docker workflow fails with "the section for 1.3.0 in
  CHANGELOG.md is empty" and no image is pushed

## ADDED Requirements

### Requirement: The release script checks the release notes of a tag
`tools/release.sh --check-notes <tag> [<file>]` SHALL run the checks of `--check-tag` and then
check the section of the tag version in `CHANGELOG.md`. When the section has text, it SHALL print
nothing and, with `<file>`, write the section text to that file. The release notes job and the
Docker check job SHALL use it, and a release with `tools/release.sh` SHALL use the same check
after the edit.

#### Scenario: A tag with release notes
- **WHEN** a maintainer runs `tools/release.sh --check-notes v1.2.0 notes.md` and `CHANGELOG.md` has a `## [1.2.0]` section with text
- **THEN** the script prints nothing, ends with status 0, and `notes.md` holds the text of the section without the link lines

#### Scenario: A tag that is not a valid version
- **WHEN** a maintainer runs `tools/release.sh --check-notes v01.2.0`
- **THEN** the script fails with "is not a semantic version", as `--check-tag` does, and does not read `CHANGELOG.md`
