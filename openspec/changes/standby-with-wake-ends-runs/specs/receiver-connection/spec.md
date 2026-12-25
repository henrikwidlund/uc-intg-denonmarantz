## ADDED Requirements

### Requirement: A standby that ended before the driver saw it keeps the connection
When the driver finds a standby of the last Remote that uses the receiver together with its end,
it SHALL NOT close the connection to the receiver and SHALL NOT stop a running connect. It SHALL
handle the end of the standby as a Remote that starts to use the receiver. A later standby SHALL
disconnect the receiver. A standby from before the driver connected the receiver for a Remote
SHALL NOT disconnect it.

#### Scenario: The driver was suspended with the Remote
- **WHEN** the driver connected the receiver for a Remote and then finds `enter_standby` and `exit_standby` of that Remote at once
- **THEN** the connection to the receiver stays open

#### Scenario: A later standby
- **WHEN** the driver found a standby together with its end, and the Remote then enters standby
- **THEN** the driver disconnects the receiver

#### Scenario: A standby before the connect
- **WHEN** the Remote went to standby before the driver connected the receiver for it, and the Remote then leaves standby
- **THEN** the driver connects the receiver and does not disconnect it
