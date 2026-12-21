# An unavailable model must not move repository data elsewhere

**Status** · Design decision for R20 and T38–T41

## Context and evidence

A team may prefer cloud review globally but require local-only review in a sensitive repository. See the [routing example](../AI.md) and [trust boundary](../SECURITY.md). This is planned behavior awaiting implementation tests.

## Decision and rationale

Resolve one connection and model together. Apply the trusted restrictions before reading project content. A missing mapping can inherit a default. A denied, disabled or broken route stops the request. Automatic fallback could disclose code to a different endpoint.

## Verification and revisit

Set a global cloud review default and a repository-local override. Remove the local connection and request review. Expect an actionable error and zero cloud requests, including discovery calls. Revisit whenever changing routing, embedding endpoints, retry policies or credential storage.