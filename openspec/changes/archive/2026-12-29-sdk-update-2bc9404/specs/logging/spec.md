## ADDED Requirements

### Requirement: WebSocket lines stay at info unless RUST_LOG names them
The log of the WebSocket crates `tungstenite` and `tokio_tungstenite` SHALL hold the lines at
info or at the log level the user picks, whichever is more severe, unless `RUST_LOG` has a level
for them. At trace, `tungstenite` logs each message in full, with secret values in clear text.

#### Scenario: Trace for the whole log
- **WHEN** the user picks the level trace for the whole log and `RUST_LOG` has no level for `tungstenite`
- **THEN** the log has no debug or trace lines of `tungstenite` or `tokio_tungstenite`

#### Scenario: RUST_LOG names the crate
- **WHEN** the driver runs with `RUST_LOG=info,tungstenite=trace`
- **THEN** the log has the trace lines of `tungstenite`
