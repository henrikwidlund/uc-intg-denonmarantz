# test-conventions Specification

## Purpose

Defines the rules that the tests of the driver follow and that a test or a check enforces, and the
rule for a failing property test, so a contributor gets the same failure locally as in CI.

## Requirements

### Requirement: Test waits use one shared limit
A test that waits until something happens SHALL use the shared wait helpers with the shared limit
of 15 s. Any other limit in a timeout, a deadline, a read timeout or an elapsed-time check outside
an assert SHALL have an `// Own limit: <reason>` comment on its line or on the 3 lines above it.
The test `waits_use_the_wait_limit` SHALL fail for such a limit in the forms that it reads; its
doc comment lists the forms that it misses.

#### Scenario: A test with its own timeout
- **WHEN** a contributor adds `timeout(Duration::from_secs(5), f)` to a test without an `// Own limit:` comment
- **THEN** `waits_use_the_wait_limit` fails and names the line

### Requirement: Each fixed sleep in a test has a class label
Each `sleep(` call in test code SHALL have a comment on its line or on the 3 lines above it that
starts with one of the labels of the sleep classes
(`// Only orders the steps:`, `// Time for ... that must not come`, `// Part of the time check:`,
`// No state shows this end:`, `// Poll step:`, `// Fake delay:`, `// Own limit:`). The test
`waits_use_the_wait_limit` SHALL fail for such a call without a label.

#### Scenario: A sleep without a label
- **WHEN** a contributor adds `sleep(Duration::from_millis(100)).await` to a test without a label
- **THEN** `waits_use_the_wait_limit` fails and names the line

### Requirement: A wait for no message has its label
Each `expect_silence(` call of the simulated Remote in the tests SHALL have a comment on its line or
on the 3 lines above it that starts with `// Time for ` and has `that must not come` on that line.
The test `waits_use_the_wait_limit` SHALL fail for such a call without this label.

#### Scenario: A wait for no message with another label
- **WHEN** a contributor adds an `expect_silence(` call with only a `// Poll step:` comment above it
- **THEN** `waits_use_the_wait_limit` fails and names the line

### Requirement: One helper builds the simulated Remote of the tests
The end-to-end tests SHALL get a simulated Remote only from one helper, which gives the simulator
the shared wait limit for each wait for a message. The test `waits_use_the_wait_limit` SHALL fail
when another test file in `src` calls `TestRemote::connect(` or `TestRemote::builder(`. The
process test in `tests/process.rs` is outside the crate: it SHALL build its own simulated Remote
with the same limit.

#### Scenario: A test that builds its own simulator
- **WHEN** a test file builds a simulated Remote itself
- **THEN** `waits_use_the_wait_limit` fails with "a test Remote built outside test_support.rs"

### Requirement: Allocation tests fail above their limits
Each allocation test SHALL count the mean allocations of one run of a hot path on the test thread
over 100 runs, and the mean bytes where it has a byte limit. A test with a limit SHALL fail when a
value is above the limit; a test with an exact count SHALL fail when the count differs. Code that
builds state once SHALL get a warm-up run before the count. The tests SHALL run with the other
tests.

#### Scenario: A change that allocates more on the update path
- **WHEN** a change makes one update of all entity attributes allocate more than 325 times or more than 20,340 bytes
- **THEN** `alloc_update_path` fails and shows the measured counts

#### Scenario: A setting that no entity shows
- **WHEN** a change makes a setting that no entity shows build an entity or allocate
- **THEN** `alloc_hidden_setting_update` fails

#### Scenario: A change of the sound settings
- **WHEN** a change makes one update of the entities of the sound settings build another number of entities than 33, or allocate more than 14 times or more than 2,250 bytes
- **THEN** `alloc_sound_settings_update` fails

### Requirement: Golden files pin the entity definitions
The entity definitions that the Remote gets SHALL be compared with the golden JSON files of three
receiver configurations that together have each entity kind. A change of a definition SHALL fail
the test. With `UPDATE_GOLDEN=1` the test SHALL write the golden files and then fail, so an update
run is never green.

#### Scenario: Writing the golden files
- **WHEN** a contributor runs `UPDATE_GOLDEN=1 cargo test --locked definitions_match_the_golden_definitions`
- **THEN** the golden files are written and the test fails; the next run without `UPDATE_GOLDEN` passes, and the diff goes into the commit

### Requirement: A failing property test keeps its case
When a property test fails, the contributor SHALL commit the regression file that proptest writes
in `proptest-regressions/`, so CI runs the failing case again.

#### Scenario: A property test fails locally
- **WHEN** a property test of a parser fails and the fix is made
- **THEN** the commit holds the new file in `proptest-regressions/` and CI runs the saved case first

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
