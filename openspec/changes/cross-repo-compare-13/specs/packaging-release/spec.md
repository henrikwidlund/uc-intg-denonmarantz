## ADDED Requirements

### Requirement: The release notes check writes its file only after the checks pass
`tools/release.sh --check-notes <tag> <file>` SHALL write `<file>` only when the tag is valid and
the section of the tag version in `CHANGELOG.md` has text. A relative `<file>` SHALL start at the
folder of the caller. When a check fails, `<file>` SHALL not be made or changed.

#### Scenario: A version without a changelog section
- **WHEN** a maintainer runs `tools/release.sh --check-notes v1.3.0 notes.md` and `CHANGELOG.md` has no `## [1.3.0]` section with text
- **THEN** the script fails with "CHANGELOG.md has no section for 1.3.0" and `notes.md` is not made or changed

#### Scenario: A relative file from another folder
- **WHEN** a maintainer runs `../tools/release.sh --check-notes v1.3.0 notes.md` in the folder `docs` and the section has text
- **THEN** the notes are in `docs/notes.md`

### Requirement: A release is made only after CI passed for the tag commit
The release job of the Build & Release workflow SHALL look for the CI run of the push to `main`
with the tag commit as its last commit, before it creates the release. It SHALL wait for a run
that is not done, at most 20 minutes. It SHALL create the release only when the run ended with
success. With no run, a run that did not pass, or a run that is not done in that time, the job
SHALL fail with a message that names the cause.

#### Scenario: CI fails for the release commit
- **WHEN** a maintainer pushes a release commit and its tag together and the CI run of that commit fails
- **THEN** the release job fails with "The CI run on main for the tag commit ended with 'failure'" and no release is made

### Requirement: The Docker image gets its tags only after CI passed for the tag commit
The job of the Docker workflow that gives the image its tags SHALL make the check of the
requirement "A release is made only after CI passed for the tag commit" before it pushes the
tags, with the same wait and the same messages. When the check fails, the image SHALL get no tag.

#### Scenario: CI fails for the commit of a Docker image
- **WHEN** a maintainer pushes a release commit and its tag together and the CI run of that commit fails
- **THEN** the merge job of the Docker workflow fails with "The CI run on main for the tag commit ended with 'failure'" and the image gets no tag

## MODIFIED Requirements

### Requirement: A version tag creates a GitHub release
A pushed tag `v<major>.<minor>.<patch>` with an optional suffix, on a commit of `main`, with a
changelog section that has text and with a passed CI run of the tag commit, SHALL create a GitHub
release with the Remote archive and the native archives. A tag with `-` in its name SHALL create
a pre-release.

#### Scenario: A pre-release tag
- **WHEN** a maintainer pushes the tag `v1.2.0-beta.1`
- **THEN** the release `v1.2.0-beta.1` is a pre-release with all archives

### Requirement: Docker image for amd64 and arm64
A version tag with a passed CI run of its commit SHALL publish a Docker image for `linux/amd64`
and `linux/arm64`, tagged with its version and, for a stable version, also with
`<major>.<minor>` and `latest`. The image SHALL be built from `scratch`, run as user `65532`,
keep its configuration in the volume `/data`, expose port 9090, and hold `LICENSE` and
`THIRD-PARTY-LICENSES.md` in `/licenses/`. A pull request SHALL build the image without pushing
it.

#### Scenario: Running the image
- **WHEN** a user runs the image of a release with a named volume
- **THEN** the driver runs as user 65532, writes `config.json` to `/data` and listens on port 9090

#### Scenario: A pull request
- **WHEN** a pull request against `main` is opened or updated
- **THEN** the Docker workflow builds both platforms and pushes nothing
