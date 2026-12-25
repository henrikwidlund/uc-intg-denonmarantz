# entity-set Specification

## Purpose

Decides which entities, simple commands and UI page buttons a receiver gets on the Remote, and gives each
entity a stable id and name, so that receivers set up with the Python integration keep working.

## Requirements

### Requirement: Entity ids follow the Python integration
The driver SHALL give the entities of a receiver the ids `media_player.<key>`, `remote.<key>`,
`select.<kind>.<key>` and `sensor.<kind>.<key>`, as the Python integration does, and
`switch.<kind>.<key>` and `number.<kind>.<key>` for its own kinds. The key is the MAC address of
the receiver, or its serial number for old receivers and Python configurations. The kind is a
snake case name, for example `sound_mode`.

#### Scenario: A sensor id
- **WHEN** a receiver with the key `0005CD000001` has the volume dB sensor
- **THEN** the sensor has the id `sensor.volume_db.0005CD000001`

### Requirement: Entity names start with the receiver name
The driver SHALL name the media player entity with the name of the receiver, and every other
entity with the name of the receiver, a space and the name of the entity kind, for example
`Remote` or `Volume dB`.

#### Scenario: The remote entity name
- **WHEN** a receiver is named `Living Room`
- **THEN** its media player is named `Living Room` and its remote entity `Living Room Remote`

### Requirement: Every receiver has a media player and a remote entity
The driver SHALL offer a media player entity and a remote entity for every configured receiver,
in both connection modes and before the receiver was ever read.

#### Scenario: A receiver that was never read
- **WHEN** a receiver is added and the driver has not read it yet
- **THEN** the available entities contain its media player and its remote entity

### Requirement: Features the receiver does not list are left out
The driver SHALL leave out the entities, simple commands and UI page buttons of a feature that the
receiver does not list in `Deviceinfo.xml`. A receiver that lists no features SHALL lose none of
them for this reason. The button mapping of the remote entity is the same for every receiver.

#### Scenario: A receiver without a dimmer
- **WHEN** a receiver lists its features and the dimmer is not one of them
- **THEN** it gets no dimmer select, no dimmer sensor and no dimmer simple commands

#### Scenario: A receiver from before the feature list
- **WHEN** a receiver lists no features
- **THEN** no entity or command is left out because of the feature list

### Requirement: Dirac parts need the Dirac option
The driver SHALL offer the Dirac filter select, the active Dirac filter sensor, the Dirac simple
commands and the Dirac UI page buttons only when the setup option "Device supports Dirac" is on.

#### Scenario: Dirac off
- **WHEN** the Dirac option of a receiver is off
- **THEN** the receiver has no Dirac filter select, no Dirac sensor and no `DIRAC_LIVE_FILTER_*` commands

### Requirement: Tuner parts need the tuner option
The driver SHALL offer the tuner band and tuner preset selects, the tuner frequency sensor, the
tuner simple commands and UI page buttons, and the channel switcher feature of the media player only
when the receiver may have a tuner: the setup option "Receiver has an AM/FM tuner" is on, or the
option is not set and the receiver has not shown that it has no tuner.

#### Scenario: No tuner
- **WHEN** the tuner option of a receiver is off
- **THEN** the receiver has no tuner selects, no tuner frequency sensor, no tuner simple commands and its media player has no channel switcher feature

### Requirement: HTTP mode offers only the values it reads
In the HTTP connection mode the driver SHALL offer a select, sensor, switch or number only when
it reads its value over HTTP. Before the first read of the receiver it SHALL offer 6 selects
(sound mode, input source, reference level, dynamic volume, dimmer, eco mode) and 7 sensors
(volume in dB, absolute volume, sound mode, input source, mute, dimmer, eco mode).

#### Scenario: HTTP before the first read
- **WHEN** a receiver in HTTP mode has not been read yet
- **THEN** it has the media player, the remote entity, the 6 selects and the 7 sensors, and no switches or numbers

### Requirement: Older receivers get the commands of their protocol version
The driver SHALL offer the simple commands and entities of older receivers according to the
`CommApiVers` value in `Deviceinfo.xml` and the brand. A receiver with an unknown value, without a
value or not read yet SHALL lose none of them for its protocol version.

#### Scenario: A receiver with HEOS
- **WHEN** a receiver reports `CommApiVers` 0301
- **THEN** it has no network favorite select, because network audio runs on HEOS

### Requirement: A changed configuration updates the entity list
When the configuration of a receiver changes, the driver SHALL remove from its available entities
each entity that the receiver does not have after the change, add each new one, and send a new
definition for each other entity whose definition changed. An error for one entity SHALL not stop
the others; that entity stays as it was. An entity added back SHALL get no value that was sent
before its removal.

#### Scenario: From telnet to HTTP
- **WHEN** a receiver is switched from telnet to the HTTP connection mode
- **THEN** the entities that need telnet leave the available entities, and the media player and the remote entity stay

#### Scenario: A new name
- **WHEN** the name of a receiver changes
- **THEN** the Remote gets an `entity_available` event with the new name for each entity of the receiver

#### Scenario: A change that no definition shows
- **WHEN** the configuration of a receiver changes in a value that no entity definition has
- **THEN** the Remote gets no `entity_available` event

### Requirement: Entities of a receiver go out in kind order
The driver SHALL add the entities of a receiver, and send the states that it reports in one
change, in this order: the media player, the remote entity, the selects, the sensors, the
switches, the numbers. Answers that the integration library builds, such as the list of available
entities and the entity states, keep the order of the library.

#### Scenario: One change of several kinds
- **WHEN** the driver reports a change of the media player, the remote entity and a select of one receiver
- **THEN** the media player change goes out before the remote change, and both go out before the select change
