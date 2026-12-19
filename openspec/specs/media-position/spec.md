# media-position Specification

## Purpose

Sends `media_position` and `media_position_updated_at` of the media player as a pair, so that
the progress bar on the Remote shows the right position and does not jump.

## Requirements

### Requirement: A position goes out with its time
A `media_position` of the media player SHALL go out with its `media_position_updated_at`. A send
without a position SHALL have no time.

#### Scenario: A new position
- **WHEN** the media player sends a new position
- **THEN** the same message has the time of that position

### Requirement: Each send has the position of now
Each media player send with a HEOS position SHALL have the position at the time of the send, in
whole seconds rounded down, and never past the length. While HEOS plays, the driver SHALL count on
from the HEOS position that it took last, and the time SHALL be the moment at which HEOS was at that
whole second. While HEOS is paused, the time SHALL be the moment at which the driver took the HEOS
position.

#### Scenario: Two sends in one second
- **WHEN** two media player sends go out 300 ms apart within the same whole second of playback
- **THEN** both have the same position and the same time

### Requirement: A new HEOS position is taken only when it moved
The driver SHALL take a position that HEOS reports only when it is the first one or HEOS cleared it,
when it differs by 2 seconds or more from the taken position counted on, when the play state or the
length changed, or after a step of the wall clock. A progress report of HEOS that the driver does
not take SHALL send nothing.

#### Scenario: HEOS reports the expected position
- **WHEN** HEOS plays and reports a progress 1 second away from the taken position counted on
- **THEN** the driver keeps the taken position and sends nothing

#### Scenario: A seek
- **WHEN** HEOS plays and reports a position 30 seconds after the taken position counted on
- **THEN** the driver takes the new position and sends it

### Requirement: A pair that shows nothing new is not sent
The driver SHALL not send a pair equal to the sent pair. When the state and length are the known
ones, it SHALL also not send: while playing with a length, a pair with the same start (time minus
position) as the sent pair; while not playing, or playing without a length, the sent position with
any time; while playing without a length, also a pair with the same start. This does not hold for
the next pair after a wake-up, a new connection or a clear of the media.

#### Scenario: HEOS plays on
- **WHEN** HEOS plays a song with a length and the next send has a pair with the same start
- **THEN** the pair is not sent

#### Scenario: Nothing plays
- **WHEN** nothing plays and a change of the media player has the position 0 again
- **THEN** the position is not sent again

### Requirement: A change to playing sends the position with the time of now
When the state becomes `PLAYING`, a pair was sent before, and the send has no position or the sent
position, the driver SHALL send the last sent position with the time of now.

#### Scenario: Play after a pause
- **WHEN** a paused song at 42 seconds plays again and the send has no position
- **THEN** the media player sends position 42 with the time of now

### Requirement: A wake-up sends the next pair
When a Remote starts to use the receiver (a wake-up, a connect or a first subscribe), and at each
new connection to the receiver, the driver SHALL send the next position pair even if it shows
nothing new. When a Remote starts to use a connected receiver whose HEOS player is in use (see heos,
"HEOS is in use only while it plays in the main zone") and has a position, the driver SHALL send the
position of now.

#### Scenario: Wake-up while HEOS plays
- **WHEN** a Remote wakes up while HEOS plays on a connected receiver
- **THEN** the media player sends the position of now with its time

### Requirement: A step of the wall clock takes the position again
When the wall clock has moved by more than 0.5 seconds against the monotonic clock, the driver SHALL
take the HEOS position again and send it, at the next HEOS change, when the HEOS player becomes
ready, or at the next wake-up of a Remote while the receiver is connected.

#### Scenario: The clock is set by NTP
- **WHEN** the wall clock jumps 2 seconds while HEOS plays, and HEOS then reports a change
- **THEN** the media player sends a pair that matches the new wall clock

### Requirement: The position of an item without a HEOS position
On a receiver with HEOS, a new HEOS item with text SHALL get position 0 and length 0 until HEOS
reports its position. An item with the same text as the last item with text (song, station, album,
artist, and both radio or both music) SHALL not count as new: its position is left out. While HEOS
is in use with an item without text, only a taken HEOS position SHALL go out. While HEOS is not in
use, for example on another source or with the main zone off, the position and length SHALL be 0.

#### Scenario: A new song without a position
- **WHEN** HEOS reports a new song before its position
- **THEN** the media player sends position 0 and length 0

#### Scenario: The same song with another picture
- **WHEN** HEOS reports the playing song again with another picture
- **THEN** the media player sends no position and the Remote keeps its pair
