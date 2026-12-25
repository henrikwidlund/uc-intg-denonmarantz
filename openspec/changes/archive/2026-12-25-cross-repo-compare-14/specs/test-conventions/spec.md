## ADDED Requirements

### Requirement: A process test starts the built driver
The tests SHALL hold one test, in `tests/process.rs`, that starts the built driver binary with an
empty configuration folder, on the loopback address and without the mDNS announcement. It SHALL
ask for the driver version as a Remote and expect the code 200, then send SIGTERM and expect the
exit code 0. It SHALL run on Unix only, need no receiver, and remove its folder. Each of its
waits SHALL have the limit of 15 s.

#### Scenario: The driver does not stop at SIGTERM
- **WHEN** a change makes the driver ignore SIGTERM
- **THEN** `the_driver_process_starts_answers_a_remote_and_stops_at_sigterm` fails with "the driver did not end after SIGTERM" and ends the driver process

#### Scenario: The driver ends with an error
- **WHEN** a change makes the driver return an error after its stop
- **THEN** the test fails for the exit code

## MODIFIED Requirements

### Requirement: One helper builds the simulated Remote of the tests
The end-to-end tests SHALL get a simulated Remote only from one helper, which gives the simulator
the shared wait limit for each wait for a message. The test `waits_use_the_wait_limit` SHALL fail
when another test file in `src` calls `TestRemote::connect(` or `TestRemote::builder(`. The
process test in `tests/process.rs` is outside the crate: it SHALL build its own simulated Remote
with the same limit.

#### Scenario: A test that builds its own simulator
- **WHEN** a test file builds a simulated Remote itself
- **THEN** `waits_use_the_wait_limit` fails with "a test Remote built outside test_support.rs"
