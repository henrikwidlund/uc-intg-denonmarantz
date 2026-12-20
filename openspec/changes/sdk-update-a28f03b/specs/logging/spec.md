## MODIFIED Requirements

### Requirement: mDNS lines stay at info unless RUST_LOG names them
The log of the mDNS crate `mdns_sd` SHALL hold the lines at info or at the log level the user
picks, whichever is more severe, unless `RUST_LOG` has a level for `mdns_sd`.

#### Scenario: Debug log without an mDNS level
- **WHEN** the driver runs with `UC_LOG_LEVEL=debug` and without `RUST_LOG`
- **THEN** the log has no debug lines of `mdns_sd`

#### Scenario: Error log without an mDNS level
- **WHEN** the user picks the level error and `RUST_LOG` has no level for `mdns_sd`
- **THEN** the log has no info or warning lines of `mdns_sd`
