## MODIFIED Requirements

### Requirement: Press-and-hold is off by default
The remote entity SHALL have the `press_and_hold` feature only when the environment
variable `UC_PRESS_AND_HOLD` is `1` or `true` at the start of the driver. Without it, each request of a
held button SHALL be sent once, as a tap.

#### Scenario: The switch is not set
- **WHEN** the driver starts without `UC_PRESS_AND_HOLD`
- **THEN** the remote entity has no `press_and_hold` feature

#### Scenario: The switch is on
- **WHEN** the driver starts with `UC_PRESS_AND_HOLD=1`
- **THEN** the remote entity has the `press_and_hold` feature
