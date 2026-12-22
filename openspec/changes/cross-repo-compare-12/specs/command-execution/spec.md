## MODIFIED Requirements

### Requirement: A command the user can send again answers OK
A command that is not done, but that the user can send again, SHALL be answered OK, and the log
SHALL say why: blocked by the state of the receiver, the receiver is not connected, the service
is not available, too many commands wait for the receiver, or the time is over. A blocked command
is logged at debug level.

#### Scenario: Not connected
- **WHEN** a Remote sends a command while the receiver cannot be reached
- **THEN** the answer is OK and the log has a line with the reason

#### Scenario: Too many commands wait
- **WHEN** 8 single commands wait for the receiver and the Remote sends one more
- **THEN** the answer is OK and the log line has `Too many commands are waiting for the receiver`

### Requirement: A bad or unsupported command gets an error answer
A command with a bad parameter SHALL get an error answer with code 400. Only these commands SHALL
get code 501: a command id that the integration library does not know for the entity, a command
for a sensor, simple command text that cannot be sent to the receiver, and `stop_send` for a
remote entity without press-and-hold. A command that the parse refuses SHALL not be queued and
SHALL not start a connect.

#### Scenario: A bad parameter
- **WHEN** a Remote sends `volume` with a value that is text
- **THEN** it gets an error with code 400 and the receiver is not connected for it

#### Scenario: stop_send without press-and-hold
- **WHEN** a Remote sends `stop_send` to a remote entity without press-and-hold
- **THEN** it gets an error with code 501 and nothing is sent

#### Scenario: A command id that the library does not know
- **WHEN** a Remote sends `select_all` to a select entity
- **THEN** it gets an error with code 501

## ADDED Requirements

### Requirement: A 501 answer of the driver names the command
The text of a 501 answer that the driver writes itself SHALL be `Unknown command: ` and the
command name or the text. A 501 answer of the integration library SHALL pass through as it is.

#### Scenario: The text of the answer to stop_send
- **WHEN** a Remote sends `stop_send` to a remote entity without press-and-hold
- **THEN** the answer has code 501 and the text `Unknown command: stop_send`

### Requirement: A library command that the driver does not know is answered OK
A command that the integration library has parsed for a media player, remote, select, switch or
number entity, and that the driver has no operation for, SHALL send nothing, be answered OK and
write a line with `The receiver has no command for ` and the command name to the log. The user
cannot act on an error for such a command.

#### Scenario: A switch command that the driver has no operation for
- **WHEN** the integration library gives the driver a switch command other than on, off and toggle
- **THEN** the answer is OK, nothing is sent and the log has `The receiver has no command for` with the command name

### Requirement: Error texts of the driver start with a capital letter
An error text that the driver writes itself, in an error answer to the Remote or in the log line
of a command that is not done, SHALL start with a capital letter and have no period at its end.
The text of a command that the state of the receiver blocks SHALL start with `Not possible: `. An
error text of the receiver library or of the integration library SHALL pass through as it is.

#### Scenario: An error answer
- **WHEN** the Remote sends `send_cmd_sequence` with 101 commands
- **THEN** the answer has code 400 and the text `A sequence must have 1 to 100 commands`

#### Scenario: A blocked command
- **WHEN** the Remote sends a toggle to a switch whose state is not known
- **THEN** the answer is OK and the log line has `Not possible: The state of the switch is not known`
