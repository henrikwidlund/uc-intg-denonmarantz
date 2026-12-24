## MODIFIED Requirements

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
