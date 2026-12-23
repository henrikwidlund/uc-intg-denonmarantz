## MODIFIED Requirements

### Requirement: A command the user can send again answers OK
A command that is not done, but that the user can send again, SHALL be answered OK, and the log
SHALL say why: blocked by the state of the receiver, the receiver is not connected, the service
is not available, too many commands wait for the receiver, or the time is over. A blocked command
is logged at debug level, or at info level when a Dirac Live filter is the reason.

#### Scenario: Not connected
- **WHEN** a Remote sends a command while the receiver cannot be reached
- **THEN** the answer is OK and the log has a line with the reason

#### Scenario: Too many commands wait
- **WHEN** 8 single commands wait for the receiver and the Remote sends one more
- **THEN** the answer is OK and the log line has `Too many commands are waiting for the receiver`

### Requirement: Error texts of the driver start with a capital letter
An error text that the driver writes itself, in an error answer to the Remote or in the log line
of a command that is not done, SHALL start with a capital letter and have no period at its end.
The log line of a command that the state of the receiver blocks SHALL have `ignored: ` before
the reason. An error text of the receiver library or of the integration library SHALL pass
through as it is.

#### Scenario: An error answer
- **WHEN** the Remote sends `send_cmd_sequence` with 101 commands
- **THEN** the answer has code 400 and the text `A sequence must have 1 to 100 commands`

#### Scenario: A blocked command
- **WHEN** the Remote sends a toggle to a switch whose state is not known
- **THEN** the answer is OK and the log line has `ignored: The state of the switch is not known`

## ADDED Requirements

### Requirement: The reason of a blocked command decides the level of its log line
The log line of a command that is not possible SHALL be at info level when the reason is a Dirac
Live filter: `Speaker settings are not changed while a Dirac Live filter is active` or
`Speaker settings are not changed while the Dirac Live filter is not known yet`. For every other
reason the log line SHALL be at debug level. The level SHALL depend on the kind of the reason and
not on its text.

#### Scenario: A Dirac Live filter is active
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends `FRONT_LEFT_UP`
- **THEN** the answer is OK and the log has a line at info level with `ignored: Speaker settings are not changed while a Dirac Live filter is active`

#### Scenario: The Dirac Live filter is not known
- **WHEN** a receiver with Dirac Live has not reported its filter and a Remote sends `FRONT_LEFT_UP`
- **THEN** the answer is OK and the log has a line at info level with `ignored: Speaker settings are not changed while the Dirac Live filter is not known yet`

#### Scenario: Another reason
- **WHEN** a Remote sends `fast_forward` to the media player
- **THEN** the answer is OK and the log has a line at debug level with `ignored: The receiver has no command for fast_forward`
