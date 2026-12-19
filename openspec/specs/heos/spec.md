# heos Specification

## Purpose

Uses HEOS on receivers that have it: the media player shows what HEOS plays on network audio,
and the transport commands go to HEOS while it is in use.

## Requirements

### Requirement: Receivers with CommApiVers 0301 or higher have HEOS
The driver SHALL open a HEOS connection only to a receiver whose `CommApiVers` is 0301 or
higher. A receiver without a `CommApiVers` SHALL count as a receiver without HEOS.

#### Scenario: An older receiver
- **WHEN** the driver connects to a receiver with `CommApiVers` 0300
- **THEN** it opens no HEOS connection

### Requirement: HEOS uses TCP port 1255
The HEOS connection SHALL go from the driver to TCP port 1255 of the receiver. The start of each
connection to a receiver with HEOS opens it, in both connection modes.

#### Scenario: A receiver with HEOS
- **WHEN** the driver connects to a receiver with `CommApiVers` 0301
- **THEN** it opens the HEOS connection to TCP port 1255 of the receiver

### Requirement: HEOS is in use only while it plays in the main zone
HEOS SHALL count as in use while the main zone is on, plays network audio, and the HEOS player
plays, is paused, or has an item with a text or a picture while its play state is not known. A
stopped HEOS player SHALL not count as in use, also when it keeps its last item: then the media
player shows the values of the receiver, as on other sources.

#### Scenario: Bluetooth on network audio
- **WHEN** the main zone plays network audio from a source that HEOS does not play, and the HEOS player is stopped and keeps its last item
- **THEN** the media player shows the title and the other values that the receiver gives

### Requirement: The media player shows the HEOS item
While HEOS is in use and its item has a text or a picture, the media player SHALL show the
title, artist, album and cover of that item. When the item has no song and no station, the title
SHALL be the name of the source.

#### Scenario: A song plays
- **WHEN** HEOS plays a new song while the main zone is on and plays network audio
- **THEN** the media player shows the title, artist, album and cover of the song

### Requirement: Repeat and shuffle come from HEOS
On a receiver with HEOS, the media player SHALL show the repeat and shuffle modes of the HEOS
player while HEOS is in use. Else it SHALL show repeat off and shuffle off.

#### Scenario: HEOS stops being in use
- **WHEN** HEOS plays with shuffle on and the user switches the main zone to another source
- **THEN** the media player shows shuffle off

### Requirement: Transport commands go to HEOS while it is in use
While HEOS is in use and its connection is open, `play_pause`, `stop`, `next`, `previous`,
`repeat` and `shuffle` of the media player SHALL go to HEOS. Volume and mute SHALL stay on the
receiver.

#### Scenario: Next track
- **WHEN** HEOS plays and a Remote sends `next`
- **THEN** the driver sends the next command to HEOS and not to the receiver

#### Scenario: Volume while HEOS plays
- **WHEN** HEOS plays and a Remote sends `volume_up`
- **THEN** the driver sends the volume command to the receiver

### Requirement: A failed HEOS connect is tried again
A failed first HEOS connect of a connection SHALL be tried again until it works or the
connection closes. During the first 3 seconds after the start, a connect that fails because the
network is not ready SHALL be tried again after 50 ms. Other failures SHALL wait 1, 2, 5 and
10 seconds, and then 30 seconds before each next try.

#### Scenario: HEOS after a wake-up
- **WHEN** the first HEOS connect after a wake-up fails because the network is not ready yet
- **THEN** HEOS is tried again within 50 ms

### Requirement: Covers go to the Remote as addresses
The driver SHALL not load or change a cover picture. The media player SHALL get the cover
address of the HEOS item as HEOS gives it, or else an address of the picture on the web server
of the receiver. The Remote loads the picture from that address.

#### Scenario: A cover from AirPlay
- **WHEN** HEOS gives a cover address on a port of the receiver for an AirPlay item
- **THEN** the media player has this address, and the Remote loads the picture from the receiver
