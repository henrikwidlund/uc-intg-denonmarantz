## ADDED Requirements

### Requirement: A command that waits is kept at a standby that ended before the driver saw it
When the driver finds a standby of the last Remote that uses the receiver together with its end,
it SHALL keep each single command that waits for the connection or for the command before it,
and SHALL send it as if no standby came. The 9 seconds of the command still apply.

#### Scenario: A command that wakes the Remote
- **WHEN** the driver finds `enter_standby`, `exit_standby` and `mute_toggle` at once while the connection to the receiver starts
- **THEN** the driver sends the mute command once the receiver is connected, and the answer is OK
