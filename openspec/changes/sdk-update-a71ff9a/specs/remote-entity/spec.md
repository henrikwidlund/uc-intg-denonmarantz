## MODIFIED Requirements

### Requirement: Without press-and-hold, stop_send is not supported
When press-and-hold is off, the remote entity SHALL not have the `press_and_hold` feature, a
`stop_send` command SHALL be answered with 501, and the request of a held button SHALL be sent
once, as a tap.

#### Scenario: stop_send without press-and-hold
- **WHEN** press-and-hold is off and the Remote sends `stop_send`
- **THEN** the answer has code 501
