# driver-runtime Specification

## Purpose

Defines how the driver starts, how it identifies itself to the Remote, which environment variables
it reads, how it is announced on the network, and how it stops. It also defines the token that a
WebSocket client must send when one is set, and the limit of 10 open WebSocket connections.

## Requirements

### Requirement: The driver identifies itself with fixed metadata
The driver SHALL report the driver id `denonavr_rs`, the name "Denon and Marantz AVR Network
Receivers (Rust)", the minimum core API version 0.20.0, and a setup schema whose first page has an
"Advanced setup" checkbox (`uc.expert`) that is off by default.

#### Scenario: The Remote reads the driver metadata
- **WHEN** a Remote asks the driver for its metadata
- **THEN** the answer has the driver id `denonavr_rs`, `min_core_api` 0.20.0 and a setup schema with the `uc.expert` checkbox set to false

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

### Requirement: The release date comes from the build or the metadata file
The driver SHALL report the value of `UC_RELEASE_DATE` at build time as its release date when the
variable is set and not blank, and else the release date of its compiled-in metadata file.

#### Scenario: A release build sets the date
- **WHEN** the driver is built with `UC_RELEASE_DATE=2026-12-19`
- **THEN** the driver metadata has the release date `2026-12-19`

### Requirement: The listen address comes from the environment
The driver SHALL listen on the address of `UC_INTEGRATION_INTERFACE` (default `0.0.0.0`) and the
port of `UC_INTEGRATION_HTTP_PORT` (default 9090).

#### Scenario: The default port
- **WHEN** the driver starts without `UC_INTEGRATION_HTTP_PORT`
- **THEN** it accepts WebSocket connections on port 9090

### Requirement: The configuration folder comes from the environment
The driver SHALL keep its files, `config.json` and `log_level.json`, in the folder of
`UC_CONFIG_HOME`, and in the working directory when the variable is not set.

#### Scenario: A configuration folder is set
- **WHEN** the driver starts with `UC_CONFIG_HOME` set to a folder that holds a `config.json`
- **THEN** the driver reads the receivers of that file

### Requirement: An empty environment variable counts as not set
An environment variable that the driver reads while it runs SHALL count as not set when it is
empty.

#### Scenario: An empty port
- **WHEN** the driver starts with `UC_INTEGRATION_HTTP_PORT` set to an empty value
- **THEN** it accepts WebSocket connections on port 9090

### Requirement: A bad listen variable stops the start
The driver SHALL NOT start when `UC_INTEGRATION_INTERFACE` is not an IP address or
`UC_INTEGRATION_HTTP_PORT` is not a port number. It SHALL log an error that names the variable.

#### Scenario: A bad port
- **WHEN** the driver starts with `UC_INTEGRATION_HTTP_PORT=abc`
- **THEN** it logs an error and the process ends without listening

### Requirement: Press-and-hold is read once at the start
The driver SHALL read `UC_PRESS_AND_HOLD` once when it starts. The values `1` and `true` SHALL turn
press-and-hold of the remote entity and the media player on, and log that it is on. No value, an
empty value, `0` and `false` SHALL leave it off. Any other value, also one that is not valid
Unicode, SHALL leave it off and log a warning.

#### Scenario: An unknown value
- **WHEN** the driver starts with `UC_PRESS_AND_HOLD=yes`
- **THEN** press-and-hold is off and the log has a warning that the value is not known

#### Scenario: Switched on
- **WHEN** the driver starts with `UC_PRESS_AND_HOLD=1`
- **THEN** the log says that press-and-hold is on

### Requirement: The driver is announced with mDNS
A build with the default features SHALL announce the driver with mDNS under the host name
`denonavr-rs.local`, or under the name of `UC_MDNS_LOCAL_HOSTNAME` with `.local` added if missing.
`UC_DISABLE_MDNS_PUBLISH` set to `true` or `1` SHALL turn the announcement off. A build without the
default features SHALL NOT announce the driver. A failed announcement SHALL be logged as a
warning, and the driver SHALL run without it.

#### Scenario: The default announcement
- **WHEN** the driver starts with the default features and no mDNS variable
- **THEN** a Remote on the same network finds the driver with mDNS at `denonavr-rs.local`

#### Scenario: Announcement turned off
- **WHEN** the driver starts with `UC_DISABLE_MDNS_PUBLISH=true`
- **THEN** the driver is not announced with mDNS and a Remote must add it by its address

### Requirement: Ctrl-C and SIGTERM stop the driver
On Ctrl-C or SIGTERM, the driver SHALL close each Remote connection with the WebSocket close code
1001, wait up to 5 seconds for the connections to end, stop, and write `Stopped` as its last log
line. The connections to the receivers SHALL NOT be closed first; they end with the process.

#### Scenario: A stop signal
- **WHEN** a Remote is connected and the driver gets SIGTERM
- **THEN** the Remote connection closes with code 1001, the log ends with `Stopped`, and the process exits

### Requirement: A second stop signal ends the process at once
A second Ctrl-C or SIGTERM while the driver stops SHALL end the process at once, with a warning
in the log.

#### Scenario: Two stop signals
- **WHEN** the driver gets SIGTERM and then a second SIGTERM before it has stopped
- **THEN** the process ends at once, without waiting for the Remote connections

### Requirement: SIGQUIT is not caught
The driver SHALL NOT catch SIGQUIT: the system default ends the process at once, without the
clean stop.

#### Scenario: SIGQUIT
- **WHEN** the driver gets SIGQUIT
- **THEN** the process ends without the close code 1001 and without the `Stopped` line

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

### Requirement: Without a token, the driver does not check who connects
When `UC_INTEGRATION_WEBSOCKET_TOKEN` is not set or empty, the driver SHALL accept a WebSocket
client that reaches its port without a check of who it is. Each such client can send commands,
run the setup and read the backup.

#### Scenario: A client on the network
- **WHEN** the driver runs without `UC_INTEGRATION_WEBSOCKET_TOKEN` and a WebSocket client on the network connects to the port of the driver
- **THEN** it can send entity commands and open the setup like a Remote

### Requirement: At most 10 connections are open at once
While 10 WebSocket connections are open, the driver SHALL refuse each new connection, and log a
warning once until it accepts connections again.

#### Scenario: An eleventh connection
- **WHEN** 10 WebSocket clients are connected and one more client connects
- **THEN** the new connection is closed at once and the 10 open connections stay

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

### Requirement: A bad setup timeout does not stop the start
When `UC_SETUP_TIMEOUT` is not a whole number of seconds, the driver SHALL start, SHALL log an
error that names the variable and the value, and SHALL treat the variable as not set.

#### Scenario: A value with a unit
- **WHEN** the driver starts with `UC_SETUP_TIMEOUT=5m`
- **THEN** the driver runs, the log has an error with `UC_SETUP_TIMEOUT` and `5m`, and a setup has no time limit

### Requirement: A token from the environment is required from each client
When `UC_INTEGRATION_WEBSOCKET_TOKEN` is set and not empty, the driver SHALL let a WebSocket
client use it only after the client has sent this token, in the `auth-token` header of the
connection request or in an `auth` message. The driver SHALL answer a wrong token with code 401
and close the connection. The token SHALL NOT appear in the log. The mDNS announcement SHALL say
that a token is needed.

#### Scenario: The right token
- **WHEN** the driver runs with `UC_INTEGRATION_WEBSOCKET_TOKEN=s3cret` and a client sends `auth` with the token `s3cret`
- **THEN** the client can send entity commands and open the setup

#### Scenario: A wrong token
- **WHEN** the driver runs with `UC_INTEGRATION_WEBSOCKET_TOKEN=s3cret` and a client sends `auth` with another token
- **THEN** the answer has code 401 and the driver closes the connection

#### Scenario: A request before the token
- **WHEN** the driver runs with `UC_INTEGRATION_WEBSOCKET_TOKEN=s3cret` and a client sends an entity command before the token
- **THEN** the answer has code 401 and nothing is sent to the receiver
