## MODIFIED Requirements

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
