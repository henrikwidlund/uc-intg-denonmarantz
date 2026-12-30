## MODIFIED Requirements

### Requirement: The media player has the HEOS features when the receiver may have HEOS
The media player of a receiver that may have HEOS SHALL also have the media position and media
duration features, also before HEOS has answered. A receiver may have HEOS when its protocol
version has HEOS, or when the version is not read yet and the receiver type may have HEOS or is
not known. The repeat and shuffle features have their own rule, see "The media player lists
repeat and shuffle while HEOS is in use".

#### Scenario: A receiver with HEOS
- **WHEN** a receiver may have HEOS
- **THEN** its media player definition has `media_position` and `media_duration`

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

## ADDED Requirements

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
