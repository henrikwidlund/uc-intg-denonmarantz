## ADDED Requirements

### Requirement: A run that waits is kept when a failed connect is tried again at once
When a connect fails and the driver starts the next one at once, because a Remote asked to
connect during it, a remote command with more than one step that waits for the connect SHALL
wait for the next connect and SHALL be sent when that connect works before the 9 seconds of the
command end. When the next connect comes only after the reconnect wait, the run SHALL end and
SHALL send no step.

#### Scenario: A sequence right after a wake-up, and the connect fails
- **WHEN** a connect runs, the Remote wakes up, asks to connect and sends a `send_cmd_sequence`, the connect fails, and the next connect works
- **THEN** the driver sends all steps of the sequence after the next connect

#### Scenario: The next connect comes only after the reconnect wait
- **WHEN** a `send_cmd_sequence` waits for a connect that no Remote asked for during it, and the connect fails
- **THEN** the driver sends no step of the sequence, also after a later connect
