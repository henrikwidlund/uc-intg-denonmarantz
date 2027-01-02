# Proposal

## Why

The requirement "The names of the Integration API come from the Integration API library" of the
dependency-management spec states two things that are not true. Its scenario says that the names
of the driver come from `uc_api`. Of the names that the driver reads from the library, only the
lists of command ids come from `uc_api`: the `ENTITY_TYPE` constants and the media types are
fixed text in `ucr-integration`. Its first sentence says that the driver takes
all names that it needs from the library, but the driver writes some command names as text. A
reader who trusts the spec would look for these names in the wrong place.

## What Changes

- The requirement covers a name that the driver takes from a crate. Such a name comes from
  `ucr-integration`.
- The scenario says that the driver uses the names of the pinned `ucr-integration` commit.
- The rule that the driver has no `uc_api` dependency of its own stays as it is.
- No code changes.

Integration API messages: none new. Entity features: none new. No change to `config.json`. No
new dependencies. Receiver commands: none new. No work in `denon-marantz` or `ucr-integration`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `dependency-management`: the requirement "The names of the Integration API come from the
  Integration API library" gets exact wording.

## Impact

- `openspec/specs/dependency-management/spec.md`, when the change is archived.
- No code, no tests, no `CHANGELOG.md` line.
