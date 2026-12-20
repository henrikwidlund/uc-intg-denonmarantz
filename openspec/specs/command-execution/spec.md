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
A command with a bad parameter SHALL get an error answer with code 400, and a command that the
driver does not support SHALL get code 501. A command that the parse refuses SHALL not be queued
and SHALL not start a connect.

#### Scenario: A bad parameter
- **WHEN** a Remote sends `volume` with a value that is text
- **THEN** it gets an error with code 400 and the receiver is not connected for it

### Requirement: A command the user can send again answers OK
A command that is not done, but that the user can send again, SHALL be answered OK, and the log
SHALL say why: blocked by the state of the receiver, the receiver is not connected, the service
is not available (also too many waiting commands), or the time is over. A blocked command is
logged at debug level.

#### Scenario: Not connected
- **WHEN** a Remote sends a command while the receiver cannot be reached
- **THEN** the answer is OK and the log has a line with the reason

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
