## ADDED Requirements

### Requirement: A tag that is not a valid version stops the release and the image
Before any build, the release notes job and the Docker check job SHALL run
`tools/release.sh --check-tag <tag>`. It SHALL fail when the tag has no leading `v`, is not a
semantic version without build metadata, or is longer than the length rule of the release script
allows. Then no release is made and no image is pushed. A release with `tools/release.sh` SHALL
refuse the same versions.

#### Scenario: A tag with a leading zero
- **WHEN** a maintainer pushes the tag `v01.2.0`
- **THEN** the step "Check the tag" fails with "is not a semantic version" and nothing is released

#### Scenario: A tag that is too long
- **WHEN** a maintainer pushes the tag `v1000.2000.30000`
- **THEN** the step "Check the tag" fails with "is longer than 14 characters" and no image is pushed
