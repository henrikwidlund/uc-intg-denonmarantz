# command-execution Specification

## Purpose

Defines what happens to an entity command between the Remote and the receiver: the parse, the
answer, the wait for a connection, the time limit, the second send and the refusals.

## Requirements

### Requirement: A command is answered before it is sent
The driver SHALL answer an entity command right after it has parsed it, before it is sent to
the receiver. An error that comes after the answer SHALL only be written to the log.

#### Scenario: A slow receiver
- **WHEN** a Remote sends `volume_up` and the receiver takes 3 seconds to accept it
- **THEN** the Remote gets the answer OK at once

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

### Requirement: A command for a stopped receiver answers 503
A command for a receiver whose device task has stopped SHALL be answered with code 503.

#### Scenario: A receiver that stopped after a failure
- **WHEN** a Remote sends a command to a receiver whose device task stopped
- **THEN** it gets an error with code 503

### Requirement: Commands that cannot be done now are not sent
The driver SHALL not send, and SHALL log at debug level: a select option that is not in the
list, a select step with an empty list or past the end with `cycle` set to false, a switch toggle
while the switch state is not known, a bass or treble step above 1 while the level is not known,
a command name for which the receiver has no command, and repeat or shuffle while HEOS does not
play.

#### Scenario: An option not in the list
- **WHEN** a Remote selects an option that the select does not list
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason

### Requirement: A command has 9 seconds
A single command SHALL have 9 seconds from the time it came. Its wait for a connect and for the
commands before it SHALL end 1 second before that time, and then nothing is sent and the log has
a line. A send that still runs at the time limit SHALL end in the background. A remote command
with more than one step SHALL wait for a connect up to the 9 seconds and then send all its steps.

#### Scenario: The connect takes too long
- **WHEN** a command waits for a connect that is not done 8 seconds after the command came
- **THEN** the command is not sent and the log says that no time is left

### Requirement: Receiver commands keep their order
Commands to the receiver SHALL be sent one at a time, in the order they came; a command after
one that waits also waits. Commands that go to HEOS SHALL not wait for the receiver commands:
they have their own order (see the HEOS requirement below).

#### Scenario: Two presses during a connect
- **WHEN** a Remote sends `volume_up` and then `mute_toggle` while a connect runs
- **THEN** the driver sends `volume_up` first and `mute_toggle` after it

### Requirement: Some commands are sent before the start ends
Media player and remote commands that do not need the receiver state SHALL be sent as soon as
the running connect has a receiver that takes commands, before the start of the connection
ends: power on and off, volume, mute on and off, cursor keys and enter, back, context menu,
info, raw text, and next, previous and stop on receivers that cannot have HEOS.

#### Scenario: Volume during the start
- **WHEN** a Remote sends `volume_up` while the start of a connection still reads the receiver
- **THEN** the command is sent before the start ends

### Requirement: A command that was surely not sent is sent once more
A command that was surely not sent, because there was no receiver or the telnet connection was
not open, SHALL be sent once more. It SHALL not be sent again after standby, a disconnect or a
setup change that connects again, when less than 1 second of its time is left, for a remote
command with more than one step, or for a command that goes to HEOS.

#### Scenario: Telnet was not open
- **WHEN** the first send of a command finds the telnet connection closed and the connect ends in time
- **THEN** the driver sends the command once more

### Requirement: At most 8 commands wait
When 8 single commands of a receiver wait for a connect or for the commands before them, the
driver SHALL not send a new single command, also not the start of a held button. It SHALL answer
it OK and log a warning, and SHALL not start a connect or end the remote runs for it. Commands
that go to HEOS, remote commands with more than one step, and the end of a held button SHALL not
be counted and SHALL never be refused for this reason.

#### Scenario: A burst of presses during a connect
- **WHEN** 8 volume commands wait for a connect and the Remote sends a ninth
- **THEN** the ninth is not sent, the answer is OK and the log has a warning

### Requirement: HEOS commands have their own limits
A HEOS command that HEOS refuses because it is busy SHALL be sent once more after 0.25 seconds.
A HEOS command SHALL end after 5 seconds at the latest, and a later HEOS command SHALL wait until
the one before is done.

#### Scenario: HEOS is busy twice
- **WHEN** HEOS answers busy to a pause command and again to the second send
- **THEN** the command is not done, the answer is OK and the log has a warning

### Requirement: A command that wakes the Remote is answered at once
The driver SHALL answer an entity command that ends the standby of a Remote right after the
parse, also while the receiver is not connected. The command SHALL then wait for the connection
within its 9 seconds.

#### Scenario: A command that wakes the Remote while the receiver is not connected
- **WHEN** a Remote in standby sends `on` and the receiver is not connected
- **THEN** the Remote gets the answer OK at once, and the receiver gets the command once it is connected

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

### Requirement: Only the bare query of the speaker preset is a query
Text of the user that starts with `SPPR` SHALL count as a command that selects a speaker preset,
unless the text is the query `SPPR ?`. White space and the case of the letters SHALL NOT count.
Text with a value and a `?`, text with a value that is not known and the name alone SHALL count
as a select. For a receiver with Dirac Live, the driver SHALL treat the Dirac Live filter as not
known after it sends such a text, as after every other speaker preset select.

#### Scenario: A value in front of the question mark
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends the text `SPPR 2?` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `SPPR 2?` and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: White space inside the name
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends the text `SP PR 1` and then `FRONT_LEFT_UP`
- **THEN** the driver does not send `CVFL UP` and the answer is OK

#### Scenario: The bare query
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends the text `SPPR ?` or ` sppr? ` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`
