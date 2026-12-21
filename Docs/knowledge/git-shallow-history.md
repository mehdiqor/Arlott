# A passing tip cannot prove that a range is valid

**Status** · Legacy finding and design decision for R13, T02 and T07

## Context and evidence

A depth-one clone hid an invalid parent during first-push validation. The same event failed in a full clone. A separate mixed history lost an empty message during parsing. Both cases were reproduced in the predecessor, as documented in [L03 and L07](../LEGACY-ANALYSIS.md).

## Decision and rationale

Establish the required base and head before checking messages. Walk the intended range by object ID and preserve empty messages. A missing base or truncated graph means the required check is incomplete. Report the missing evidence and block approval. An authorized fetch may supply it. Checking only the visible tip would create a false success.

## Verification and revisit

Run the [history fixtures](../TESTING.md) in a disposable full clone and a shallow clone. The shallow run must never accept an incomplete range. With complete history both readers must identify the same offending commit. Revisit when changing first-push policy, event translation or Git backends.