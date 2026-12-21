# Resolve both formats through one policy schema

**Status** · Verified on macOS ARM64

**Reviewed** · 2026-12-22

**Area and references** · R03, T05, [configuration contract](../CONFIGURATION.md), [v1 schema](../../crates/config/schema/v1.json)

## Context and evidence

A YAML loader can expand aliases or accept values that a JSON reader treats differently. A map reader can also lose repeated keys before validation. The [executable fixtures](../../apps/cli/tests/read_only.rs) compare normalized policies, exercise duplicate and unknown keys and verify the locations of rejected fields.

## Decision and rationale

Build the value tree and its source map together with bounded readers. Use the same embedded JSON Schema for both formats and disable remote resolution. Merge objects recursively, replace arrays as a unit and remove their former source entries. Keep the ordering of arrays and compute the digest from normalized JSON. Formatting and source names stay outside the digest.

A supplied trusted baseline defines mandatory gates and policy-sensitive actions. Resolve it independently and reject weakening changes in the effective policy. The diagnostic retains the current and trusted source. Keep hook arguments and plugin options out of display projections, and defer authorization for execution to the trust boundary.

## Consequences and verification

Run `cargo test -p arlott --test read_only --locked`. The YAML and JSON examples must match by digest. Unknown keys must report the file, location and remedy. The migration preview must identify each changed field and preserve the fixture bytes. The first preview supports version 0 and the legacy `classic` profile spelling.

## Revisit when

Recheck semantics and editor behavior as workflow profiles and provider event translation join the CLI. Full plan equivalence depends on the workflow compiler. A protected policy needs an independently supplied source until event-specific selection is implemented.