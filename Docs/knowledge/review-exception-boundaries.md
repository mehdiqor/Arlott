# Bind exceptions to one rule and exact subject

**Status** · Verified on macOS ARM64

**Reviewed** · 2026-12-22

**Area and references** · R02, R05, T07, [review validation](../CLI-REFERENCE.md), [trusted exceptions](../CONFIGURATION.md), L05 and L06

## Context and evidence

A source branch exception allowed the predecessor to skip unrelated validation. The [review fixtures](../../apps/cli/tests/read_only.rs) supply a legacy source branch, an invalid target and an invalid title. They exercise an exact trusted exception, a different source branch, an expired exception and an attempt to lower severity from the proposed policy.

## Decision and rationale

Review validation checks the source name, the configured target and message policy independently. Resolve the expected target from the named route or the caller's explicit trusted target. An active exception requires the trusted policy, a waivable rule, the exact branch or object ID, a reason and a future expiry. Record each applied exception alongside remaining findings.

## Consequences and verification

`cargo test -p arlott --test read_only --locked` verifies that only the nominated source naming finding is waived. Both the target and title still fail. Renamed classic and single-branch targets validate without needing unrelated branches. Attempts to relax a trusted policy fail before evaluation.

## Revisit when

Use protected source and exact provider identities when event translation is integrated. Provider approval, check status and merge authorization require their own evidence and stay outside these text checks.