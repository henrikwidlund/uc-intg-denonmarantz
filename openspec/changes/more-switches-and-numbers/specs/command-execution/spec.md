## MODIFIED Requirements

### Requirement: Commands that cannot be done now are not sent
The driver SHALL not send, and SHALL log at debug level: a select option that is not in the
list, a select step with an empty list or past the end with `cycle` set to false, a switch toggle
while the switch state is not known, a number step above one step of the number while its value
is not known, a number value outside the range that the receiver lists, a command name for which
the receiver has no command, and repeat or shuffle while HEOS does not play.

#### Scenario: An option not in the list
- **WHEN** a Remote selects an option that the select does not list
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason

#### Scenario: A number step with an unknown value
- **WHEN** the center level is not known and a Remote sends `increment` with step 1 for it
- **THEN** nothing is sent to the receiver, the answer is OK and the log has the reason
