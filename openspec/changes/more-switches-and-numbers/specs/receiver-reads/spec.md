## ADDED Requirements

### Requirement: Four sound values are asked once after the start
In telnet mode, the driver SHALL ask for the center level, dialog control, LFE level and bass
sync once per connection, after the answers of the start are in, and SHALL NOT wait for the
answers. The start SHALL NOT ask them. A value that the receiver does not offer, or that the stored
probe found absent, SHALL be left out. When telnet is not open at that time, they are not asked
on that connection. They SHALL NOT be asked again when telnet opens again.

#### Scenario: A receiver that never answers the center level
- **WHEN** a receiver that does not answer `PSCLV ?` connects
- **THEN** the driver sends `PSCLV ?` once after the answers of the start are in, and the start does not end later for it

#### Scenario: A value with a stored answer
- **WHEN** a receiver with the stored answered query `PSLFE ?` connects and answers `PSLFE 05` to the ask after the start
- **THEN** `PSLFE ?` is not among the queries that the start waits for, and the LFE level number shows -5

#### Scenario: A first answer after the start
- **WHEN** a receiver without stored answered queries answers the `PSLFE ?` that the driver sent after the start with `PSLFE 05`
- **THEN** `config.json` gets `"answered_queries": ["PSLFE ?"]` and the receiver gets the LFE level number

#### Scenario: A value that the probe found absent
- **WHEN** the stored probe has the LFE level as absent and the center level as unknown
- **THEN** the driver sends `PSCLV ?` after the start and does not send `PSLFE ?`

#### Scenario: Telnet is back
- **WHEN** the telnet link of a connected receiver drops and opens again
- **THEN** the driver asks the extra values again and does not send the four queries again

#### Scenario: HTTP mode
- **WHEN** a receiver is connected in HTTP mode
- **THEN** the driver sends none of the four queries

### Requirement: The Dirac Live filter is read again when the main zone goes on
In telnet mode, when the main zone of a receiver with Dirac Live goes on, the driver SHALL ask for the selected Dirac Live filter again. A receiver in standby can leave the query of
the start without an answer, and the commands of the speaker settings need the filter. This read,
and the reads while the filter is not known, SHALL ask also when the receiver is not known to have
the query.

#### Scenario: Power on
- **WHEN** the main zone of a receiver with Dirac Live goes from standby to on
- **THEN** the driver sends `PSDIRAC ?`

#### Scenario: Dirac Live only in the setup
- **WHEN** the setup has the Dirac Live flag, the device information of the receiver does not list Dirac Live, and its main zone goes on
- **THEN** the driver sends `PSDIRAC ?`

#### Scenario: Dirac Live only in the device information
- **WHEN** the setup has no Dirac Live flag, the receiver lists Dirac Live, and its main zone goes on
- **THEN** the driver sends `PSDIRAC ?`
