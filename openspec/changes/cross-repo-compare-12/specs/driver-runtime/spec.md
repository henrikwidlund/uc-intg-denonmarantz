## MODIFIED Requirements

### Requirement: The driver version comes from the build
The driver SHALL report as its version, in this order: the value of `UC_VERSION` at build time,
when it is set and not blank, without white space at its ends and without a leading `v`; else the
version from `git describe` for the nearest `v<digit>` tag, without the leading `v`: the tag on a
tagged commit, `<tag>g<hash>` after a pre-release tag, and `<tag>-g<hash>` after a stable tag;
else the commit hash; else the package version followed by `-non-git`.

#### Scenario: A release build
- **WHEN** the driver is built with `UC_VERSION=v1.2.3`
- **THEN** the driver reports the version `1.2.3`

#### Scenario: A commit after a pre-release tag
- **WHEN** the driver is built without `UC_VERSION` at the commit `84959f4`, two commits after the tag `v0.0.9-pre01`
- **THEN** the driver reports the version `0.0.9-pre01g84959f4`

#### Scenario: A commit after a stable tag
- **WHEN** the driver is built without `UC_VERSION` at the commit `84959f4`, two commits after the tag `v0.0.9`
- **THEN** the driver reports the version `0.0.9-g84959f4`

### Requirement: A build from changed sources is marked dirty
A version from git SHALL end with `+d` when a build input (`src`, `resources`, `locales`,
`.cargo`, the Cargo files, `rust-toolchain.toml`, the build scripts) has a change that is not
committed, or a file that git does not track and does not ignore. The mark SHALL be left out
when it does not fit, as the requirement "The dirty mark takes the room of hash characters" says.
A version from `UC_VERSION` or without git data SHALL get no mark.

#### Scenario: A build with changed sources
- **WHEN** the driver is built from a git checkout without `UC_VERSION` and a file in `src` differs from the commit
- **THEN** the reported version ends with `+d`

#### Scenario: A new file that git does not track
- **WHEN** the driver is built from a git checkout without `UC_VERSION` and `locales` has a new file that git does not track and does not ignore
- **THEN** the reported version ends with `+d`

### Requirement: A failed start is logged and ends the process
The driver SHALL log an error and end the process when it cannot read its metadata, cannot read
the configured receivers, cannot load the setup texts, cannot bind its port, cannot add the
stored receivers to the library, or when the library refuses its metadata, for example a release
date that is not `YYYY-MM-DD`.

#### Scenario: The port is in use
- **WHEN** another program listens on the port of the driver and the driver starts
- **THEN** the log has the line `Cannot start the driver:` with the reason and the process ends with an error

#### Scenario: A bad config.json that cannot be moved
- **WHEN** `config.json` is not valid JSON and the driver cannot rename it
- **THEN** the log has the line `Cannot read the configured receivers:` with the reason and the process ends with an error

## ADDED Requirements

### Requirement: The driver version has at most 20 bytes
A version from git SHALL have at most 20 bytes: the hash after a tag, and a commit hash without a
tag, SHALL be cut to fit. The build SHALL stop when fewer than 4 hash characters fit after a tag,
and when the version from any source is empty or longer than 20 bytes.

#### Scenario: The hash is cut to fit
- **WHEN** `git describe` gives `0.0.4-pre04-31-g7e804a1c9d0e` and no build input has a change
- **THEN** the reported version is `0.0.4-pre04g7e804a1c`, which has 20 bytes

#### Scenario: A version that is too long
- **WHEN** the driver is built with a `UC_VERSION` of 21 characters, not counting a leading `v`
- **THEN** the build stops with an error that says the version is longer than 20 bytes

#### Scenario: A tag that is too long
- **WHEN** the driver is built without `UC_VERSION` on a commit after a tag that leaves fewer than 4 hash characters
- **THEN** the build stops with "leaves fewer than 4 hash characters in a version of 20 bytes"

### Requirement: The dirty mark takes the room of hash characters
The `+d` mark SHALL count for the 20 bytes of the version: the hash is cut so that the
version with the mark fits.
After a tag, the mark SHALL be left out when fewer than 4 hash characters would be left. On a
tagged commit, it SHALL be left out when the version would be longer than 20 bytes.

#### Scenario: A commit after a tag with a change
- **WHEN** `git describe` gives `0.0.4-pre04-31-g7e804a1c` and a build input has a change
- **THEN** the reported version is `0.0.4-pre04g7e804a+d`

#### Scenario: No room for the mark
- **WHEN** `git describe` gives `0.0.4-pre04-abc-2-g7e804a1` and a build input has a change
- **THEN** the reported version is `0.0.4-pre04-abcg7e80`, without the mark
