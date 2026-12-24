# receiver-reads Specification

## Purpose

Keeps the view of the driver on the receiver current: telnet events, the reads at the start of
a connection and after a change, the HTTP reads, the signal check, and what a receiver lacks.

## Requirements

### Requirement: Telnet values come as events, HTTP mode reads on a timer
With telnet open, the driver SHALL take the receiver values from the events of the receiver. In
the connection mode _Use HTTP connection_, it SHALL read the state of the receiver every 10
seconds. After a command that goes over HTTP, it SHALL read the values that the command changes,
when no other command came for 0.5 seconds, and at most 2 seconds after the first command.

#### Scenario: HTTP mode
- **WHEN** a receiver is connected in HTTP mode and the user changes the volume on the receiver
- **THEN** the media player shows the new volume after the next read, about 10 seconds later at most

### Requirement: The start asks the extra values of the receiver
After a connect in telnet mode, the driver SHALL ask the receiver for the values that its
entities need beyond the ones that the start reads, and for the values of older receivers. It
SHALL ask only for a value that the receiver may have: the brand has a query for it, its
`CommApiVers` has it, `Deviceinfo.xml` does not leave its feature out, and the stored probe did
not find it absent.

#### Scenario: A feature that is not listed
- **WHEN** the `Deviceinfo.xml` of a receiver lists its features without the speaker preset
- **THEN** the driver does not send the speaker preset query after the connect

### Requirement: Telnet that opens again is followed by a read
When telnet opens on a connection after it was down or could not open at the start, the driver
SHALL read the state over HTTP once and ask the extra values again, unless such a read still
runs. It SHALL not read over HTTP when telnet opens with the start of the connection.

#### Scenario: Telnet is back
- **WHEN** the telnet link of a connected receiver drops and opens again
- **THEN** the driver reads the state over HTTP once and asks the extra values again

### Requirement: Reads of the start that failed are tried again
In telnet mode, when the answers of the start are in, at most 25 seconds after the start, the
driver SHALL read the web pages of the start that failed again, up to 3 times, each try 4 seconds
after the one before, until they are read. Pages that answered 404, or 500 to both tries, are not
read again. After these tries, it SHALL wait 4 more seconds and ask the telnet queries of the
start that got no answer once more.

#### Scenario: A busy receiver
- **WHEN** a telnet query of the start gets no answer because the receiver is busy, and all web pages of the start were read
- **THEN** the driver asks the query once more 4 seconds after the answers of the start are in

### Requirement: Values that depend on a change are asked again
While telnet is open, after a change of the speaker preset, the Dirac filter, MultEQ, Dynamic EQ
or the main zone source, the driver SHALL ask the receiver over telnet for the values that depend
on it, 1.5 seconds after the change, only the ones that the receiver may have. The first value of
such a setting after a connect counts as a change. Queries without an answer SHALL be asked once
more 4 seconds after the read, while the same telnet link is open.

#### Scenario: A new speaker preset
- **WHEN** the speaker preset changes on a receiver connected with telnet
- **THEN** the driver asks for the values that depend on it, and asks the unanswered ones once more

#### Scenario: Telnet is down
- **WHEN** the main zone source changes while telnet is down
- **THEN** the driver does not ask for the values that depend on it

### Requirement: The signal check over telnet
While telnet is open, a receiver with `CommApiVers` 0301 or higher SHALL be asked for the signal
info about every N seconds while its main zone is on. N comes from the setup option: default 5,
0 turns the check off, else 3 to 3600. A query that got no answer three times in a row SHALL be
left out until a line of its value comes.

#### Scenario: The main zone is off
- **WHEN** the main zone of a receiver connected with telnet is off
- **THEN** the driver does not ask for the signal info

### Requirement: The signal read over HTTP
In the connection mode _Use HTTP connection_ while the last state read over HTTP worked, and in
telnet mode while telnet is down and a state read over HTTP worked since, the driver SHALL read
the signal over HTTP, with no `CommApiVers` or power condition, every N seconds of the setup
option, rounded up to a step of 10 seconds. In telnet mode, 0 SHALL turn this read off. In HTTP
mode, 0 SHALL read only the `AppCommand0300` settings every 10 seconds, on a receiver that is
read with `AppCommand`.

#### Scenario: Telnet is down
- **WHEN** the signal check is 15 seconds and telnet is down
- **THEN** the driver reads the signal over HTTP every 20 seconds

#### Scenario: HTTP mode with the check off
- **WHEN** the signal check is 0 and a receiver that is read with `AppCommand` is connected in
  HTTP mode
- **THEN** the driver reads only the `AppCommand0300` settings, every 10 seconds

### Requirement: Missing web pages are stored and not read again
A web interface page that answers 404, or that answers HTTP 500 to both tries on two connects of
the same driver run, SHALL be stored as missing and not read again. New receiver values that the
driver stores, or a setup without missing sources, SHALL clear these marks. A connect that looks
the receiver up and finds the stored receiver values SHALL keep them.

#### Scenario: A page the receiver does not have
- **WHEN** a web page answers 404
- **THEN** the driver stores it in `missing` and does not read it on later connects

### Requirement: A missing web interface is stored
With no stored web interface port, two connects in which both web ports refuse the connection,
with no answer of the web interface between them, SHALL store that the web interface is missing.
Then no web page is read. A connect that looks the receiver up, new receiver values that the
driver stores, or a setup without missing sources SHALL clear this mark.

#### Scenario: The receiver is found again
- **WHEN** the web interface is stored as missing and a connect looks the receiver up
- **THEN** the driver reads the web interface again

### Requirement: Signal values that never answer are marked absent
In telnet mode with a stored probe, the driver SHALL store HDR, the FRL rate and the extended
colorimetry as absent after the receiver did not answer their query three times in a row with
the main zone on. A line of the value from the receiver SHALL remove the mark.

#### Scenario: A receiver without HDR info
- **WHEN** the HDR query gets no answer three times in a row with the main zone on
- **THEN** HDR is stored as absent and the signal check does not ask for it

### Requirement: Preset and favorite names are read once per telnet link
While telnet is open, the driver SHALL ask for the names of the tuner presets or network
favorites once per telnet link, the first time the main zone is on and plays the tuner or network
audio, on a receiver that has them. It SHALL store new names in `config.json` 1 second after the
last name came.

#### Scenario: The tuner plays
- **WHEN** the main zone switches to the tuner for the first time on a telnet link
- **THEN** the driver asks for the tuner preset names and stores the answers

### Requirement: A saved preset reads the names again
In telnet mode, a raw command that saves a tuner preset or a network favorite SHALL make the
driver ask for these names again after the command is sent, on a receiver that has them.

#### Scenario: A favorite is saved
- **WHEN** a Remote sends the raw command that saves network favorite 1
- **THEN** the driver asks for the network favorite names and stores the new name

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
In telnet mode, when the main zone of a receiver with Dirac Live goes on, the driver SHALL ask for
the selected Dirac Live filter again. Only while the start of the connection runs, it SHALL NOT
ask when the receiver has reported its filter and the filter does not count as not known. This
read, and the reads while the filter is not known, SHALL ask also when the receiver is not known
to have the query.

#### Scenario: Power on
- **WHEN** the main zone of a receiver with Dirac Live that has not reported its filter goes from standby to on
- **THEN** the driver sends `PSDIRAC ?`

#### Scenario: Power on with a known filter during the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the filter does not count as not known, and the main zone goes from standby to on before the answers of the start of the connection are in
- **THEN** the driver does not send `PSDIRAC ?`

#### Scenario: Power on with a known filter after the start
- **WHEN** the receiver has reported `PSDIRAC OFF`, the filter does not count as not known, the answers of the start of the connection are in, and the main zone goes from standby to on
- **THEN** the driver sends `PSDIRAC ?`, and the filter counts as not known until the receiver answers it

#### Scenario: Power on while the filter counts as not known
- **WHEN** the receiver has reported `PSDIRAC OFF` and then a new speaker preset, has not answered a `PSDIRAC ?` since, and its main zone goes from standby to on
- **THEN** the driver sends `PSDIRAC ?`

#### Scenario: Dirac Live only in the setup
- **WHEN** the setup has the Dirac Live flag, the device information of the receiver does not list Dirac Live, the receiver has not reported its filter, and its main zone goes on
- **THEN** the driver sends `PSDIRAC ?`

#### Scenario: Dirac Live only in the device information
- **WHEN** the setup has no Dirac Live flag, the receiver lists Dirac Live and has not reported its filter, and its main zone goes on
- **THEN** the driver sends `PSDIRAC ?`
