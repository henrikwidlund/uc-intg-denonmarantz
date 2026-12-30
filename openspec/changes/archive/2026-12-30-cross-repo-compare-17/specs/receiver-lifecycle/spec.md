## MODIFIED Requirements

### Requirement: The log names a change of the receiver values
When the receiver reports other receiver values than the stored ones, and its serial number and
MAC address do not show another receiver, the driver SHALL write an info line that says that the
receiver values changed, with the receiver type, the port and the read method. The Remote takes
the new features of the media player. For new UI pages and simple commands, the user adds the media
player and remote entities again after such a line.

#### Scenario: A firmware update changes the values
- **WHEN** the driver connects to a receiver that reports other receiver values than the stored ones
- **THEN** the log has an info line with `receiver values changed`, the receiver type, the port and the read method
