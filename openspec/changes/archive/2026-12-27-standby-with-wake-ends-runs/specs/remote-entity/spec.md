## ADDED Requirements

### Requirement: A standby that ended before the driver saw it ends a run that sends
When the driver finds a standby of the last Remote that uses the receiver together with its end,
for example after the driver was suspended with the Remote, it SHALL end each remote run of the
receiver that has started to send, before its next step. A remote run that still waits for the
connection or for the command before it SHALL be kept and sent in full.

#### Scenario: A sequence that sends from before the standby
- **WHEN** a `send_cmd_sequence` with 10 steps has sent its first step, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends no further step of the sequence

#### Scenario: A sequence that wakes the Remote
- **WHEN** the driver finds `enter_standby`, `exit_standby` and a `send_cmd_sequence` with 3 steps at once while the connection to the receiver starts
- **THEN** the driver sends all 3 steps once the receiver is connected

#### Scenario: A sequence that waits for the command before it
- **WHEN** a `send_cmd_sequence` with 3 steps waits for the command before it, and the driver then finds `enter_standby` and `exit_standby` of the Remote at once
- **THEN** the driver sends all 3 steps once the command before it has ended
