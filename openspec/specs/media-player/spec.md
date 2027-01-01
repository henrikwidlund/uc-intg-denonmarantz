# media-player Specification

## Purpose

Defines the media player entity of a receiver: its features, its state, the commands it accepts,
the volume scale, the source and sound mode lists and the media information it shows. It also
says how the media player answers a hold and `stop_send` with and without press-and-hold, and
when it lists the repeat and shuffle features.

## Requirements

### Requirement: The media player has the features of a receiver
The media player SHALL have the device class `receiver` and the features on and off, toggle,
volume, volume up and down, mute toggle, mute, unmute, play and pause, stop, next, previous, the
media title, artist, album, image and type, source select, the direction pad, menu, context menu
and info. It SHALL add sound mode select when sound modes are on, and the channel switcher when
the receiver may have a tuner.

#### Scenario: A receiver without a tuner
- **WHEN** a receiver has the tuner option off
- **THEN** its media player has no `channel_switcher` feature

### Requirement: The media player has the HEOS features when the receiver may have HEOS
The media player of a receiver that may have HEOS SHALL also have the media position and media
duration features, also before HEOS has answered. A receiver may have HEOS when its protocol
version has HEOS, or when the version is not read yet and the receiver type may have HEOS or is
not known. The repeat and shuffle features have their own rule, see "The media player lists
repeat and shuffle while HEOS is in use".

#### Scenario: A receiver with HEOS
- **WHEN** a receiver may have HEOS
- **THEN** its media player definition has `media_position` and `media_duration`

### Requirement: The volume uses a 0 to 100 scale
The media player SHALL show the volume as the volume in dB plus 80, rounded down to a whole
number from 0 to 100, so that the Remote never shows a higher volume than the receiver has. A
`volume` command above the top of the scale that the receiver lists SHALL set the highest 0.5 dB
step at or below that top.

#### Scenario: A volume above the listed scale
- **WHEN** the receiver lists 80 as the top of its scale and the Remote sends `volume` with 100
- **THEN** the receiver is set to 80

#### Scenario: A volume that is not whole
- **WHEN** the receiver reports -30.5 dB
- **THEN** the media player shows the volume 49

### Requirement: Volume up and down follow the volume step option
A volume up or volume down command SHALL send one receiver step (0.5 dB) with the volume step
option at 0.5 dB, and two receiver steps with the option at 1 dB. A failure of the second step
SHALL be written to the log and not reported as an error.

#### Scenario: A 1 dB step
- **WHEN** the volume step option is 1 dB and the Remote sends `volume_up`
- **THEN** the driver sends two volume up commands to the receiver

### Requirement: Channel up and down select tuner presets
`channel_up` and `channel_down` SHALL send the HD Radio preset up and down commands while the
main zone plays the HD Radio tuner, and the tuner preset up and down commands otherwise.

#### Scenario: Channel up on the tuner
- **WHEN** the main zone plays the tuner and the Remote sends `channel_up`
- **THEN** the driver sends the tuner preset up command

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

### Requirement: A source that cannot be selected sends nothing
A `select_source` command with a name that is not in the source list, or with a source that the
receiver library refuses, SHALL send nothing to the receiver, also no power on. A valid source
SHALL turn the receiver on first, because the input switch works only while it is on.

#### Scenario: An unknown source
- **WHEN** the Remote sends `select_source` with a name that is not in the list
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason

### Requirement: A sound mode name selects a list entry or a group
A `select_sound_mode` command SHALL first select the entry of the receiver list with that name,
else the sound mode group with that select code, else the group of a list name that the receiver
library knows, if that group has a select code. Another name SHALL send nothing.

#### Scenario: A name from an older list
- **WHEN** an activity sends a sound mode name that is not in the current receiver list but belongs to a group with a select code
- **THEN** the driver selects that group

### Requirement: Simple commands and text reach the receiver
The media player SHALL list the simple commands that the receiver has. A name of the command
table SHALL run the receiver library call of that command, which checks the state and the range.
Other text of 1 to 28 printable ASCII characters that is not a command name of the remote entity
SHALL be sent to the receiver as it is. Both follow the command-execution rule for speaker
settings. Empty text, longer text or text with other characters SHALL be answered with 501.

#### Scenario: Raw text
- **WHEN** the Remote sends the simple command `PSDYNVOL MED`
- **THEN** the driver sends `PSDYNVOL MED` to the receiver

#### Scenario: Text that is too long
- **WHEN** the Remote sends a simple command of 29 characters that is not in the command table
- **THEN** the answer has code 501 and nothing is sent

#### Scenario: A speaker setting with an active Dirac Live filter
- **WHEN** the receiver has reported `PSDIRAC 2` and the Remote sends the simple command `SUBWOOFER_OFF` or `CVFL 50`
- **THEN** nothing is sent to the receiver and the answer is OK

### Requirement: Commands the receiver does not have are answered OK
A command of the Integration API that a receiver has no command for, for example `fast_forward`,
`seek`, a digit or a color key, SHALL send nothing, be answered OK and write a line to the log.
Repeat and shuffle SHALL do the same while HEOS is not in use, also while the media player does
not list them.

#### Scenario: Fast forward
- **WHEN** the Remote sends `fast_forward` to the media player
- **THEN** the answer is OK, nothing is sent and the log has the reason

#### Scenario: Repeat while the media player does not list it
- **GIVEN** the main zone plays an HDMI source and the media player has no `repeat` feature
- **WHEN** the Remote sends `repeat` to the media player, for example from an activity
- **THEN** the answer is OK, nothing is sent to HEOS or to the receiver and the log has the reason

### Requirement: The media player shows the media information of the source
While the receiver is on, the media player SHALL show the title, artist and album that the
receiver or HEOS reports for the source, and for the tuner the frequency as title and the band as
artist when the receiver gives no other text. When no title is known, the title SHALL be the shown
name of the source. While the receiver is off, the source and the media texts SHALL be empty.

#### Scenario: A source without media
- **WHEN** the main zone plays an HDMI source
- **THEN** the media title is the shown name of that source

#### Scenario: A media source without a title
- **WHEN** the main zone plays network audio and the receiver reports no title
- **THEN** the media title is the shown name of that source

### Requirement: The media player state follows the main zone
While the receiver is connected, the media player SHALL show `OFF` while the main zone is off or in
standby, `UNKNOWN` while its power is not known, and `ON` while it is on. While it is on, it SHALL
show `PLAYING` when HEOS or the receiver reports that the source plays, and `PAUSED` when HEOS
reports a pause or after a pause command on network audio.

#### Scenario: Standby
- **WHEN** the main zone of a connected receiver goes to standby
- **THEN** the media player state is `OFF`

### Requirement: The media player is unavailable without a connection
While the receiver is not connected, the media player state SHALL be `UNAVAILABLE`, except while
the driver keeps the last state through a disconnect that was asked for or through a connect that
starts again at once.

#### Scenario: A failed connect
- **WHEN** the connect to the receiver fails
- **THEN** the media player state is `UNAVAILABLE`

### Requirement: A pause on network audio shows PAUSED
After a pause command on network audio, the media player SHALL show the state `PAUSED`, because
the receiver does not tell a pause from a stop.

#### Scenario: Pause on network audio
- **WHEN** network audio plays without HEOS and the Remote sends `play_pause`
- **THEN** the media player state becomes `PAUSED`

### Requirement: A command name of the remote entity is not sent as text
A simple command of the media player with the name `send_cmd` or `send_cmd_sequence` SHALL send
nothing, be answered OK and write a line to the log, as `send_cmd` of the remote entity does for
these names and for `stop_send`. The command `stop_send` of the media player SHALL send nothing.
Without press-and-hold it SHALL be answered with 501: it is a command id that the integration
library does not know for a media player without press-and-hold. With press-and-hold it SHALL be
answered OK.

#### Scenario: send_cmd as a simple command
- **WHEN** the Remote sends the simple command `send_cmd` to the media player
- **THEN** the answer is OK, no text is sent to the receiver and the log has the reason

#### Scenario: stop_send to the media player
- **WHEN** press-and-hold is off and the Remote sends the command `stop_send` to the media player
- **THEN** the answer has code 501 and no text is sent to the receiver

#### Scenario: stop_send to the media player with press-and-hold
- **WHEN** press-and-hold is on, no button is held and the Remote sends `stop_send` to the media player
- **THEN** the answer is OK and no text is sent to the receiver

### Requirement: Commands the driver does not know are answered OK
A digit above 9, a repeat mode that the driver does not know, and a media player command of the
integration library that the driver does not know SHALL send nothing, be answered OK and write a
line to the log, like each command that the receiver has no command for. The rule for the
commands of all entities is in command-execution, "A library command that the driver does not
know is answered OK".

#### Scenario: A digit above 9
- **WHEN** the media player gets a digit command with a digit above 9
- **THEN** the answer is OK, nothing is sent and the log has the reason

### Requirement: A hold without press-and-hold is not supported
A hold or a release that the integration library passes to the media player while press-and-hold
is off SHALL send nothing and be answered with 501, as the remote entity answers it. The
integration library turns a request with `press: true` into a tap for a media player without
press-and-hold, so a Remote does not reach this path today.

#### Scenario: A hold while press-and-hold is off
- **WHEN** press-and-hold is off and the integration library passes a hold of `volume_down` to the media player
- **THEN** the answer has code 501 and nothing is sent to the receiver

### Requirement: The media player lists repeat and shuffle while HEOS is in use
The media player SHALL list the `repeat` and `shuffle` features while HEOS is in use (see heos,
"HEOS is in use only while it plays in the main zone"). It SHALL NOT list them while the driver
knows that HEOS is not in use. The definition at the start of the driver, and of a receiver that
is added, SHALL have neither. A receiver without HEOS SHALL never list them.

#### Scenario: The start of the driver
- **WHEN** the driver starts with a stored receiver that may have HEOS
- **THEN** its media player definition has `media_position` and `media_duration`, and no `repeat` and no `shuffle`

#### Scenario: A connect on a usual source
- **WHEN** the driver connects to a receiver whose main zone plays an HDMI source
- **THEN** the Remote gets no new definition of the media player

#### Scenario: HEOS starts to play
- **GIVEN** the media player has no `repeat` and no `shuffle` feature
- **WHEN** the main zone is on, plays network audio, and the HEOS player starts to play
- **THEN** the Remote gets an `entity_available` event for the media player with `repeat` and `shuffle` after `media_duration`

#### Scenario: HEOS plays at the connect
- **WHEN** the driver connects to a receiver whose main zone plays network audio while the HEOS player plays
- **THEN** the media player gets the `repeat` and `shuffle` features

#### Scenario: HEOS is paused
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the HEOS player is paused
- **THEN** the media player still lists both, and the Remote gets no new definition

#### Scenario: The user switches to another source
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the user switches the main zone to an HDMI source
- **THEN** the Remote gets an `entity_available` event for the media player without `repeat` and without `shuffle`

#### Scenario: HEOS stops
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the HEOS player stops while the main zone stays on network audio
- **THEN** the media player has no `repeat` and no `shuffle` feature

#### Scenario: The main zone is turned off
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the main zone of the connected receiver goes to standby
- **THEN** the media player has no `repeat` and no `shuffle` feature

#### Scenario: A receiver that cannot have HEOS
- **WHEN** a receiver with `CommApiVers` 0300 is on and plays network audio
- **THEN** its media player has none of `media_position`, `media_duration`, `repeat` and `shuffle`, and the Remote gets no new definition

### Requirement: The repeat and shuffle features keep their value while the HEOS state is not known
The media player SHALL keep the `repeat` and `shuffle` features as they are while the driver does
not know whether HEOS is in use: while the receiver is not connected, while the power or the
source of the main zone is not known, and, while the main zone plays network audio, while the
HEOS connection is not open or HEOS has not given the state of its player. The two features SHALL
change only on a known value.

#### Scenario: The standby of the Remote
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the Remote goes to standby and the driver disconnects from the receiver
- **THEN** the media player still lists `repeat` and `shuffle`

#### Scenario: A wake-up while HEOS still plays
- **GIVEN** the media player lists `repeat` and `shuffle`, and the driver disconnected for the standby of the Remote
- **WHEN** the Remote wakes up, the driver connects again and HEOS still plays in the main zone
- **THEN** the Remote gets no new definition of the media player

#### Scenario: A lost connection
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the connection to the receiver is lost
- **THEN** the media player keeps both features while it is `UNAVAILABLE`

#### Scenario: HEOS does not answer on network audio
- **GIVEN** the media player has no `repeat` and no `shuffle` feature
- **WHEN** the main zone plays network audio and the HEOS connection cannot be opened
- **THEN** the media player still has no `repeat` and no `shuffle` feature, and the Remote gets no new definition

#### Scenario: The HEOS connection closes while HEOS plays
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the HEOS connection closes while the main zone stays on network audio
- **THEN** the media player still lists `repeat` and `shuffle`

### Requirement: A change of the repeat and shuffle features keeps the entity
When the `repeat` and `shuffle` features change, the driver SHALL give the media player a new
definition with the same id, the current name and its other features. The media player SHALL
keep its attributes and the subscriptions of the Remotes. A changed configuration, for example a
new name, and a restart of the receiver after a panic SHALL keep the two features as they are. A
receiver that is removed and added again SHALL start without them.

#### Scenario: A new name while HEOS is in use
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** a setup gives the receiver a new name
- **THEN** the media player has the new name and still lists `repeat` and `shuffle`

#### Scenario: Press-and-hold
- **GIVEN** press-and-hold is on
- **WHEN** HEOS starts to play in the main zone
- **THEN** the media player lists `repeat` and `shuffle` and still has the `press_and_hold` feature

#### Scenario: A restart after a panic
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** the driver restarts the receiver after an internal error
- **THEN** the media player still lists `repeat` and `shuffle`, and the Remote gets no new definition for the restart alone

#### Scenario: A receiver that is added again
- **GIVEN** HEOS plays and the media player lists `repeat` and `shuffle`
- **WHEN** a setup removes the receiver and adds it again
- **THEN** the new media player has no `repeat` and no `shuffle` feature until the driver knows that HEOS is in use
