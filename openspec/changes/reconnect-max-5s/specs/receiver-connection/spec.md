## MODIFIED Requirements

### Requirement: A failed connect is tried again with a growing wait
After a failed connect, the driver SHALL connect again after a wait, only while the connection
is wanted: a Remote uses the receiver or a command connected it, and no disconnect came since.
The wait SHALL be 0.5 seconds after the first failed try and twice as long after each further
failed try, at most 5 seconds, and up to a fifth shorter at random. It SHALL count from the
start of the failed try and SHALL end at least 50 ms after the end of that try.

#### Scenario: Three failed tries
- **WHEN** three connects of a wanted receiver fail in a row, each within 100 ms
- **THEN** the next tries start about 0.5, 1 and 2 seconds after the start of the failed ones, each up to a fifth earlier

#### Scenario: A slow failed connect
- **WHEN** the first connect of a wanted receiver fails after 3 seconds
- **THEN** the next try starts 50 ms after the end of the failed one

#### Scenario: No Remote uses the receiver anymore
- **WHEN** the Remote that used the receiver enters standby during the wait
- **THEN** the driver makes no further connect tries

#### Scenario: Many failed tries
- **WHEN** ten connects of a wanted receiver fail in a row, each within 100 ms
- **THEN** the wait before the next try is at most 5 seconds
