# 29. Use Lingarr's configured OpenAI model for subtitle translation

Date: 2026-12-13

## Status

Accepted

Amends the translation decisions in [ADR 0028](0028-explicit-high-risk-operations.md)
and [ADR 0023](0023-action-limits.md).

## Context

The operator already uses OpenAI in Lingarr and accepts metered usage
without a per-job cost ceiling. Running a separate local translation
service would require additional capacity and language models.

## Decision

Use Lingarr's configured OpenAI model and credential for guarded starts
and retries. Keep the credential inside Lingarr. Only execution sends
subtitle text to OpenAI. Name the provider and lack of a per-job cost
cap in the review. Bind the model and provider evidence to the exact
plan. Reject changed settings, unsupported providers and existing files.
Keep request limits, readiness checks and single-use claims. Never
automatically retry uncertain submissions or switch providers.

## Consequences

Subtitle text leaves the installation. OpenAI usage can incur charges
even if no output is saved. An explicit retry can incur charges again.
The operator manages account limits separately. No additional translation
service is required. The normal Lingarr queue retains its own behavior.
