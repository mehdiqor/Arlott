# A passing tip cannot prove that a range is valid

**Status** · Verified for T07 on macOS ARM64 with Git 2.48.1

## Context and evidence

A depth-one clone hid an invalid parent during first-push validation. The same event failed in a full clone. A separate mixed history lost an empty message during parsing. Both cases were reproduced in the predecessor, as documented in [L03 and L07](../LEGACY-ANALYSIS.md).

## Decision and rationale

Establish the required base and head before checking messages. Walk the intended range by object ID and preserve empty messages. A missing base or truncated graph means the required check is incomplete. Report the missing evidence and block approval. An authorized fetch may supply it. Checking only the visible tip would create a false success.

## Implemented verification

The [executable fixtures](../../apps/cli/tests/read_only.rs) validate a genuine empty range, empty commit messages at each position, a depth-one clone and zero, missing or unreachable push bases. The adapter resolves full IDs with Git, enumerates the selected range and reads exact raw messages using gitoxide or the reftable CLI path. [Reader parity fixtures](../../crates/git/tests/repository.rs) cover both formats.

T07 conservatively blocks shallow repositories and legacy grafts. It permits a complete divergent range for a target comparison and uses the separate previous-revision constraint for push validation. A forbidden-line check intersects the selected range with commits reachable from the pinned forbidden tip outside the same base. This excludes shared ancestry already in the base.

## Revisit

Run `cargo test --workspace --all-features --locked` for the [history fixtures](../TESTING.md). Revisit when adding authorized fetch, provider event translation or a proof that can establish a complete range inside a shallow repository.