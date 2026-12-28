## ADDED Requirements

### Requirement: A run that wakes the Remote is sent in full on a live connection
When the driver finds a standby of the last Remote that uses the receiver together with its end
and with a remote command with more than one step that came after that end, it SHALL send all
steps of that command, also while the receiver is connected. It SHALL still end each remote run
from before the standby that has started to send.

#### Scenario: A sequence that wakes the Remote while the receiver is connected
- **WHEN** the receiver is connected, and the driver finds `enter_standby`, `exit_standby` and a `send_cmd_sequence` with 3 steps at once
- **THEN** the driver sends all 3 steps

#### Scenario: A repeat that wakes the Remote while the receiver is connected
- **WHEN** the receiver is connected, and the driver finds `enter_standby`, `exit_standby` and a `send_cmd` with `repeat: 3` at once
- **THEN** the driver sends the command 3 times

#### Scenario: A run from before the standby and a sequence that wakes the Remote
- **WHEN** a `send_cmd` with `repeat: 20` has sent its first step, and the driver then finds `enter_standby`, `exit_standby` and a `send_cmd_sequence` with 3 steps at once
- **THEN** the driver sends no further step of the repeat, and it sends all 3 steps of the sequence
