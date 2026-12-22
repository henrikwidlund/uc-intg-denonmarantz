## MODIFIED Requirements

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
