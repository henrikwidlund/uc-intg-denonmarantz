## MODIFIED Requirements

### Requirement: The source list shows the sources in use
The source list SHALL contain the sources that are in use on the receiver, and also the sources
that are turned off when the option "Show all sources" is on. A name that two shown sources share
SHALL get the telnet name of the source in parentheses, or its default name when it has no telnet
name. This SHALL repeat while two names are equal, so all names differ and each source can be
selected. The name of a current source that is not shown SHALL differ from them too.

#### Scenario: A hidden source
- **WHEN** a source is turned off in the receiver and "Show all sources" is off
- **THEN** the source is not in the source list

#### Scenario: A name that is equal to another name with its telnet name
- **WHEN** the source `GAME` is named `TV (SAT/CBL)`, and the sources `SAT/CBL` and `MPLAY` are both named `TV`
- **THEN** the source list has `TV (SAT/CBL) (GAME)`, `TV (SAT/CBL) (SAT/CBL)` and `TV (MPLAY)`, and each name selects its source

### Requirement: Simple commands and text reach the receiver
The media player SHALL list the simple commands that the receiver has. A name of the command
table SHALL run the receiver library call of that command, which checks the state and the range.
Text of 1 to 28 printable ASCII characters that is not a name of the command table and not a
command name of the remote entity SHALL be sent to the receiver as it is. Empty text, longer text
or text with other characters SHALL be answered with 501.

#### Scenario: Raw text
- **WHEN** the Remote sends the simple command `PSDYNVOL MED`
- **THEN** the driver sends `PSDYNVOL MED` to the receiver

#### Scenario: Text that is too long
- **WHEN** the Remote sends a simple command of 29 characters that is not in the command table
- **THEN** the answer has code 501 and nothing is sent

## ADDED Requirements

### Requirement: A command name of the remote entity is not sent as text
A simple command of the media player with the name `send_cmd`, `send_cmd_sequence` or `stop_send`
SHALL send nothing, be answered OK and write a line to the log, as `send_cmd` of the remote entity
does for these names.

#### Scenario: send_cmd as a simple command
- **WHEN** the Remote sends the simple command `send_cmd` to the media player
- **THEN** the answer is OK, no text is sent to the receiver and the log has the reason

### Requirement: Commands the driver does not know are answered OK
A digit above 9, a repeat mode that the driver does not know, and a media player command of the
integration library that the driver does not know SHALL send nothing, be answered OK and write a
line to the log, like each command that the receiver has no command for. The rule for the
commands of all entities is in command-execution, "A library command that the driver does not
know is answered OK".

#### Scenario: A digit above 9
- **WHEN** the media player gets a digit command with a digit above 9
- **THEN** the answer is OK, nothing is sent and the log has the reason
