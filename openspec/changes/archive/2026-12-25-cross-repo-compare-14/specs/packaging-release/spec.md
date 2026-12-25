## ADDED Requirements

### Requirement: The Remote package has no mDNS announcement
The build for the Remote SHALL be made without the default features, so that the binary has no
mDNS announcement of the driver. The native binaries and the Docker image SHALL keep the default
features. The search for receivers with mDNS SHALL be part of every build.

#### Scenario: The Remote package on a Remote
- **WHEN** a user installs the Remote archive of a build on a Remote and runs the setup
- **THEN** the driver runs, is not announced with mDNS, and the setup finds receivers on the network

#### Scenario: A native binary on a computer
- **WHEN** a user starts the `linux-arm64` binary of the same build on a computer with no mDNS variable
- **THEN** a Remote on the same network finds the driver with mDNS
