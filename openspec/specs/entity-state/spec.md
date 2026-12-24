# entity-state Specification

## Purpose

Decides which entity states the Remote gets and when: the first states after a connect, the
known values that stay while the receiver answers its start, and which attributes go with each
change.

## Requirements

### Requirement: Changes are collected before a send
The driver SHALL collect the changes of a receiver and of its HEOS player for 50 ms after the
first change, and then send the attributes that the changes can touch.

#### Scenario: A burst of changes
- **WHEN** the receiver reports a new source and a new sound mode within 20 ms
- **THEN** the Remote gets one change per entity for both values

### Requirement: All entities go out after a connect
After a connect, in both connection modes, the driver SHALL send the states of all entities at
once, or at the end of the HEOS wait below. The Remote gets the values that changed.

#### Scenario: A connect
- **WHEN** the driver connects to a receiver that does not play network audio
- **THEN** it sends the states of all entities of the receiver at once

### Requirement: Known values stay while the start answers
Until the start of a connection has its answers (telnet queries; in HTTP mode the web pages), at
most 30 seconds, while the entities are available and the main zone is on, an entity SHALL keep a
known value that the send lacks: a select option or list, a sensor value with its unit, a switch
state, a number value, the sound mode and its list, and the media title, artist, album and
picture of the same source. A kept title keeps position and length. Four numbers keep it longer,
see number-entities.

#### Scenario: Wake-up of the Remote
- **WHEN** the Remote wakes up, the driver connects, and the sound mode of the receiver is not read yet
- **THEN** the sound mode select keeps its option until the receiver gives the new one

#### Scenario: The start is over
- **WHEN** the start of the connection has its answers, or 30 seconds have passed
- **THEN** the driver sends all entities with the values that it has, also empty ones, except an empty value of the center level, dialog control, LFE level and bass sync numbers that have a known value

### Requirement: The source name is no known media title
While the start answers, a media player title equal to the name of the source SHALL count as not
known: a known title of the same source SHALL stay.

#### Scenario: A wake-up between two songs
- **WHEN** the start of a connection sends the name of the source as the title and the known title of the same source is a song
- **THEN** the media player keeps the song title

### Requirement: The first send waits for HEOS on network audio
In the first second of a connection, on a receiver with HEOS whose main zone is on and plays
network audio, the sends SHALL wait while HEOS connects or its player has not given the repeat
and shuffle modes. After a failed HEOS connect, they SHALL wait only if the next HEOS try of the
library comes within that second. The end of the wait SHALL send all entities.

#### Scenario: Network audio plays at the connect
- **WHEN** the driver connects to a receiver that plays network audio and HEOS is ready after 300 ms
- **THEN** the first send of the media player has what HEOS plays

#### Scenario: HEOS does not come in time
- **WHEN** the driver connects to a receiver that plays network audio and HEOS is not ready after 1 second
- **THEN** the driver sends all entities without what HEOS plays

### Requirement: The play state stays after a wake-up until HEOS reports it
On a receiver with HEOS, when the last media player state that the driver sent is on, playing,
paused or buffering, the media player SHALL keep this state after a connect while the main zone
is on and plays network audio, until HEOS reports its play state, a play/pause, stop, next,
previous, off or toggle command to the receiver worked, or the start of the connection ends.

#### Scenario: Music plays during the standby
- **WHEN** the Remote wakes up while HEOS plays and the driver connects
- **THEN** the media player keeps showing playing and does not show on in between

### Requirement: Only changed attributes are sent
The driver SHALL send to the Remote only the attributes that differ from the last value that it
sent; the media position pair follows its own rules. A volume or mute that is not known SHALL be
left out.

#### Scenario: The volume changes
- **WHEN** the receiver reports a new volume
- **THEN** the media player change has the volume and no other attribute

### Requirement: An unavailable entity takes all values of the send
An entity that gets the state `UNAVAILABLE` SHALL take all values of that send, also empty ones,
also while the start of the connection has not answered.

#### Scenario: The connection is lost
- **WHEN** a Remote uses the receiver and the connection is lost during the start
- **THEN** the entities show unavailable and do not keep their old values

### Requirement: A connection shows after the first states
After a connect, the Remote SHALL see the receiver as connected only after the first states of
the connection were sent, or 1.5 seconds after the connect if none were sent.

#### Scenario: The first states are late
- **WHEN** the first send of a connection waits 1 second for HEOS
- **THEN** the entities are shown with their new states, not with the states from before the connect

### Requirement: Values of removed entity kinds are forgotten
When the entities of a receiver change, for example after new receiver values or a setup
change, the driver SHALL forget the known values of the selects, sensors, switches and numbers
that are gone, so that an entity that comes back gets no old values.

#### Scenario: An entity comes back
- **WHEN** a sensor is removed after new receiver values and is added again later
- **THEN** the sensor gets no value from before its removal
