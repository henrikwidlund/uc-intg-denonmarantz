## MODIFIED Requirements

### Requirement: The suspended wake check runs with and without a command
The step `suspended_wake` SHALL run twice: with the wake-up alone, and with a `DIM ?` command
with a repeat of 3 sent right after the wake-up. With the wake-up alone, the driver SHALL log
that it found the standby together with its end. With the command, the command SHALL be answered
OK, and the driver log SHALL show that its run started to send and was not cut.

#### Scenario: A driver that does not find the standby with its end
- **WHEN** the driver does not log, with the wake-up alone, that it found the standby together with its end
- **THEN** the step fails and names the line of the link that came, or that none came

#### Scenario: A run of the wake-up that is cut
- **WHEN** the driver logs, with the command, that the run of `DIM ?` ended before it sent all its steps
- **THEN** the step fails and names how the run ended
