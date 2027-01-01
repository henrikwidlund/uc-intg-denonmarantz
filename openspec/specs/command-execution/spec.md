# command-execution Specification

## Purpose

Defines what happens to an entity command between the Remote and the receiver: the parse, the
answer, the wait for a connection, the time limit, the second send and the refusals. It also
holds the Dirac Live rules, because a Dirac Live filter is measured for one speaker setup: no
command changes a speaker setting while a filter is active or not known. The rules also say
which events make the filter not known.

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
is logged at debug level, or at info level when a Dirac Live filter is the reason.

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
while the switch state is not known, a number step above one step of the number while its value
is not known, a number value outside the range that the receiver lists, a command name for which
the receiver has no command, and repeat or shuffle while HEOS does not play.

#### Scenario: An option not in the list
- **WHEN** a Remote selects an option that the select does not list
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason

#### Scenario: A number step with an unknown value
- **WHEN** the center level is not known and a Remote sends `increment` with step 1 for it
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
The log line of a command that the state of the receiver blocks SHALL have `ignored: ` before
the reason. An error text of the receiver library or of the integration library SHALL pass
through as it is.

#### Scenario: An error answer
- **WHEN** the Remote sends `send_cmd_sequence` with 101 commands
- **THEN** the answer has code 400 and the text `A sequence must have 1 to 100 commands`

#### Scenario: A blocked command
- **WHEN** the Remote sends a toggle to a switch whose state is not known
- **THEN** the answer is OK and the log line has `ignored: The state of the switch is not known`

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

### Requirement: Speaker settings are not changed while a Dirac Live filter is active
While a receiver with Dirac Live reports a selected filter, or has not reported its filter on
telnet, the driver SHALL send no command that changes a speaker setting: subwoofer off, the
subwoofer levels and level adjust, the channel levels except the tactile channel, the center
level, front height, the surround back mode, bass sync, the dialog level and its level adjust.
The answer SHALL be OK and the log SHALL have the reason at info level. A receiver without Dirac
Live SHALL get all commands.

#### Scenario: A filter is active
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends `FRONT_LEFT_UP`
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason at info level

#### Scenario: The filter is not reported yet
- **WHEN** a receiver with Dirac Live has not reported its filter and a Remote sends `SUBWOOFER_OFF`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: The filter is off
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends `SUBWOOFER_OFF`
- **THEN** the driver sends `PSSWR OFF`

#### Scenario: Text that starts like a speaker setting
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `cvfl 50` or `PSSWL ON`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: Bass sync and the dialog level
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `BASS_SYNC_UP`, `DIALOG_LEVEL_UP` or `send_cmd` with `PSDIL ON`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: The effect speaker selection and the tactile channel
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSP:FH` and then with `CVTTR ON`
- **THEN** the driver sends `PSSP:FH` and `CVTTR ON`

#### Scenario: A query
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSWL ?`, `PSSWL2 ?`, `CV?` or `CVFL ?`
- **THEN** the driver sends the query

#### Scenario: Text with a value before the question mark
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSWR OFF?` or `CVFL 50?`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: A toggle of a subwoofer that is off
- **WHEN** the receiver has reported `PSDIRAC 2` and `PSSWR OFF`, and a Remote sends `SUBWOOFER_TOGGLE`
- **THEN** the driver sends `PSSWR ON`

#### Scenario: A toggle of a subwoofer that is on
- **WHEN** the receiver has reported `PSDIRAC 2` and `PSSWR ON`, and a Remote sends `SUBWOOFER_TOGGLE`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: Subwoofer on and a speaker preset
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends `SUBWOOFER_ON` and then `SPEAKER_PRESET_2`
- **THEN** the driver sends `PSSWR ON` and `SPPR 2`

#### Scenario: A sequence
- **WHEN** the receiver has reported `PSDIRAC 2` and a Remote sends a sequence of `CURSOR_UP` and `SUB1_UP`
- **THEN** the driver sends the cursor command, and the sequence ends without `CVSW UP`

#### Scenario: A receiver without Dirac Live
- **WHEN** a receiver without Dirac Live gets `SUBWOOFER_OFF` and `FRONT_LEFT_UP` from a Remote
- **THEN** the driver sends `PSSWR OFF` and `CVFL UP`

#### Scenario: HTTP mode
- **WHEN** a receiver with Dirac Live is connected in HTTP mode and a Remote sends `FRONT_LEFT_UP`
- **THEN** nothing is sent to the receiver: the filter is reported only on telnet

### Requirement: The Dirac Live filter is not known after a speaker preset change or a telnet reconnect
After the driver selects a speaker preset or a Dirac Live filter slot, after the receiver reports
a new speaker preset, after telnet was down, and, once the start of the connection is over, after
the main zone goes on or the driver sends a command that can turn it on, the driver SHALL treat
the filter as not reported until the receiver answers a filter query that the driver sent after
that point. The driver SHALL send that query, and again after each command while no answer is in.

#### Scenario: A speaker command right after a speaker preset command
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends `SPEAKER_PRESET_2` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `SPPR 2` and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: The receiver answers that the filter is off
- **WHEN** the receiver answers that `PSDIRAC ?` with `PSDIRAC OFF` and a Remote sends `FRONT_LEFT_UP` again
- **THEN** the driver sends `CVFL UP`

#### Scenario: A speaker command right after a filter slot select
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends `DIRAC_LIVE_FILTER_SLOT1`, the text `PSDIRAC 1` or a slot option of the Dirac filter select, and then `SUBWOOFER_OFF` before the receiver reports the slot
- **THEN** the driver sends `PSDIRAC 1` and not `PSSWR OFF`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: Filter off and the filter query
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote sends `DIRAC_LIVE_FILTER_OFF` or the text `PSDIRAC ?`, and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

#### Scenario: The receiver reports a new speaker preset
- **WHEN** the receiver has reported `PSDIRAC OFF` and then reports `SPPR 2`, and a Remote sends `FRONT_LEFT_UP` before the driver has a new answer to `PSDIRAC ?`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: A telnet reconnect
- **WHEN** the telnet connection was down and is up again, and the receiver has not answered a `PSDIRAC ?` since
- **THEN** a command that changes a speaker setting is not sent, also when the last reported filter was off

#### Scenario: Changes of the receiver state were lost
- **WHEN** the receiver has reported `PSDIRAC OFF`, the driver is told that it did not get every change of the receiver state, and a Remote sends `FRONT_LEFT_UP` before the driver has a new answer to `PSDIRAC ?`
- **THEN** nothing is sent to the receiver and the answer is OK, and `CVFL UP` is sent when the command comes again after the receiver answered `PSDIRAC OFF`

#### Scenario: The main zone goes on after the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, the main zone goes from standby to on, and a Remote sends `FRONT_LEFT_UP` before the driver has a new answer to `PSDIRAC ?`
- **THEN** nothing is sent to the receiver and the answer is OK, and `CVFL UP` is sent when the command comes again after the receiver answered `PSDIRAC OFF`

#### Scenario: A speaker command right after a power on of the driver
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, the main zone is in standby, and a Remote sends power on, the power toggle or the text `ZMON` and then `FRONT_LEFT_UP`, also as the next step of one sequence, before the receiver reports the main zone on
- **THEN** the driver sends `ZMON` and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: A speaker command later in the same sequence
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, the main zone is on, and a Remote sends one sequence of power on and `FRONT_LEFT_UP` with a delay of 3 s between the steps
- **THEN** the driver sends `ZMON`, asks `PSDIRAC ?` during the delay, and sends `CVFL UP` after the receiver answered `PSDIRAC OFF`; without a delay it does not send `CVFL UP`

#### Scenario: The main zone goes on during the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the main zone goes from standby to on before the answers of the start of the connection are in, and a Remote sends `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

#### Scenario: The receiver does not answer
- **WHEN** the receiver does not answer `PSDIRAC ?` after a speaker preset change
- **THEN** the commands that change a speaker setting stay refused until the receiver answers a later `PSDIRAC ?` or the driver connects again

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

### Requirement: A first speaker preset report after the start makes the Dirac Live filter not known
When the receiver reports its speaker preset for the first time on a connection after the start
of the connection has ended, the driver SHALL treat the Dirac Live filter as not reported until
the receiver answers a filter query that the driver sent after that report. A first report
during the start SHALL NOT have this effect: the start reads the filter itself. The driver SHALL
NOT send one more query at the start for this.

#### Scenario: The receiver does not answer the preset query of the start
- **WHEN** the receiver has reported `PSDIRAC OFF` and has not answered `SPPR ?`, the answers of the start of the connection are in, the receiver then reports `SPPR 2`, and a Remote sends `FRONT_LEFT_UP` before the driver has a new answer to `PSDIRAC ?`
- **THEN** nothing is sent to the receiver and the answer is OK, the driver asks `PSDIRAC ?`, and `CVFL UP` is sent when the command comes again after the receiver answered `PSDIRAC OFF`

#### Scenario: The first report comes during the start
- **WHEN** the receiver answers `SPPR ?` of the start with `SPPR 1` and `PSDIRAC ?` with `PSDIRAC OFF`, and a Remote sends `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

### Requirement: A source select of the select entity makes the Dirac Live filter not known after the start
After the driver sends an option of the input source select, once the start of the connection is
over, the driver SHALL treat the Dirac Live filter as not reported until the receiver answers a
filter query that the driver sent after the select, as after a source select of the media
player. This SHALL hold also when the main zone is on already. Before the end of the start the
select SHALL NOT have this effect.

#### Scenario: A speaker command right after a source select from standby
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, the main zone is in standby, and a Remote selects an option of the input source select and then sends `FRONT_LEFT_UP` before the receiver reports the main zone on
- **THEN** the driver sends the source select and not `CVFL UP`, the answer is OK, and the driver asks `PSDIRAC ?`

#### Scenario: A source select before the end of the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are not in yet, and a Remote selects an option of the input source select and then sends `FRONT_LEFT_UP`
- **THEN** the driver sends the source select and `CVFL UP`

### Requirement: A select option that is not valid leaves the Dirac Live filter as it is
An option of the speaker preset select, the Dirac filter select or the input source select that
is not in the list SHALL send nothing, SHALL be answered OK, and SHALL NOT make the driver treat
the Dirac Live filter as not reported.

#### Scenario: A speaker preset that does not exist
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote selects the option `3` of the speaker preset select and then sends `FRONT_LEFT_UP`
- **THEN** the driver sends no `SPPR` command, both answers are OK, and the driver sends `CVFL UP`

### Requirement: The filter is asked again after each select that makes it not known
After the send of a speaker preset option, a Dirac Live filter slot option or, once the start of
the connection is over, an input source option has ended, the driver SHALL ask the Dirac Live
filter again without waiting for another command. This SHALL hold also when the command was
answered with a timeout before its send ended.

#### Scenario: A speaker preset option
- **WHEN** the receiver has reported `PSDIRAC OFF` and a Remote selects the option `2` of the speaker preset select
- **THEN** the driver sends `SPPR 2` and then asks `PSDIRAC ?`

#### Scenario: The send ends after the timeout answer
- **WHEN** a Remote selects a slot option of the Dirac filter select, the command is answered with a timeout, and its send ends later
- **THEN** the driver asks `PSDIRAC ?` after the send has ended, without another command

### Requirement: A source select of the remote entity makes the Dirac Live filter not known after the start
After the driver sends a simple command that selects the source of the main zone (`INPUT_PHONO`
to `INPUT_HD_RADIO`) or text of the user that starts with `SI` and is not the query `SI?`, once
the start of the connection is over, the driver SHALL treat the Dirac Live filter as not
reported until the receiver answers a filter query that the driver sent after the command. This
SHALL hold also when the main zone is on already. White space and the case of the letters SHALL
NOT count.

#### Scenario: A speaker command right after a source select
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, and a Remote sends `INPUT_TV` or the text `SICD` and then `FRONT_LEFT_UP`
- **THEN** the driver sends the source select and not `CVFL UP`, both answers are OK, and the driver asks `PSDIRAC ?`

#### Scenario: The source query
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, and a Remote sends the text `SI?` or ` si ? ` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

#### Scenario: A source select of another zone
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are in, and a Remote sends the text `Z2TV` and then `FRONT_LEFT_UP`
- **THEN** the driver sends `CVFL UP`

#### Scenario: A source select before the end of the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the answers of the start of the connection are not in yet, and a Remote sends `INPUT_TV` and then `FRONT_LEFT_UP`
- **THEN** the driver sends the source select and `CVFL UP`

### Requirement: Text of a speaker setting is a query only with a known name in front of the question mark
Text of the user for a speaker setting SHALL count as a query only when it is the name of the
setting and `?`, `CV` with the code of a channel and `?`, or `PSSWL` with the digit of a
subwoofer and `?`. Every other text of these settings with a `?` SHALL count as a command that
changes a speaker setting. White space and the case of the letters SHALL NOT count.

#### Scenario: A digit that is a value
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSBSC 8?`, `PSSWL 5?` or `CV1?`
- **THEN** nothing is sent to the receiver and the answer is OK

#### Scenario: A subwoofer and a channel
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `PSSWL2 ?` or `CVSW2 ?`
- **THEN** the driver sends the query

#### Scenario: A channel that is not known
- **WHEN** the receiver has reported `PSDIRAC 1` and a Remote sends `send_cmd` with `CVXX ?`
- **THEN** nothing is sent to the receiver and the answer is OK

### Requirement: A command that waits is kept at a standby that ended before the driver saw it
When the driver finds a standby of the last Remote that uses the receiver together with its end,
it SHALL keep each single command that waits for the connection or for the command before it,
and SHALL send it as if no standby came. The 9 seconds of the command still apply.

#### Scenario: A command that wakes the Remote
- **WHEN** the driver finds `enter_standby`, `exit_standby` and `mute_toggle` at once while the connection to the receiver starts
- **THEN** the driver sends the mute command once the receiver is connected, and the answer is OK
