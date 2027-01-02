# Design

## Context

Current State Analysis, measured at commit `bf83710` (`main`, `ucr-integration` pin `b2ee909`):

- `openspec/specs/dependency-management/spec.md:96-103` has the requirement. Its first sentence
  says that the driver takes the names that it needs (command ids, entity types, media types)
  from `ucr-integration`. Its scenario says that after a library update "the names of the
  driver come from that `uc_api`".
- In `ucr-integration` at `b2ee909`, `MediaPlayerCommand::NAMES` and `RemoteCommand::NAMES` are
  the name lists of the `uc_api` enums. `ENTITY_TYPE` of each entity kind and
  `media::MediaType::as_str` are text written in the library
  (`crates/ucr-integration/src/entity/media_player.rs`, `crates/ucr-integration/src/media.rs`).
- The driver writes some command names as text: `stop_send` in `named`
  (`src/entities/media_player.rs:743`), the three command names of the remote entity in
  `simple_text` (`src/entities/media_player.rs:874`), and the names of
  `NO_COMMAND_WITH_PARAMETER` in the same file.

## Goals / Non-Goals

**Goals:**

- The requirement and its scenario state only what is true for the code.

**Non-Goals:**

- A change of code, or a rule against names written as text in the driver.

## Decisions

1. **The requirement covers a name that the driver takes from a crate.** A name written as text
   in the driver is not covered: the driver needs such names where the library has no list that
   fits, for example the three command names of the remote entity.
   - Alternative: require every name to come from the library. Rejected: the code would need
     lists that the library does not have.
2. **The scenario names the `ucr-integration` commit as the source of the names.** This is true
   for the lists taken from `uc_api` and for the text written in the library. The part on the
   one `uc_api` crate in the lock file stays.

## Risks / Trade-offs

Failure Mode Analysis (what the Remote gets, the receiver):

- [The spec is read as a rule for all names] → the new first sentence limits it to a name taken
  from a crate. Nothing reaches the Remote or the receiver: only spec text changes.

Bounds: none new.

## Migration Plan

No stored data, setting or code changes. Verification target: the OpenSpec validate commands and
`tools/openspec-version.py`; default features, no build needed.

## Open Questions

None.
