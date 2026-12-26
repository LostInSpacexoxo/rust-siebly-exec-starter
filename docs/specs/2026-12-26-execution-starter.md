# Tokio execution starter 0.1.0

## Goal
Turn local siebly-sdk-bridge SSE events into bounded, dry-run-first limit decisions for the ten supported exchanges. Leave signing and broker attribution to the bridge and SDKs.

## Decisions
- Use HTTP on loopback. Support existing bridges for public and simulated work. For writes use an authenticated managed bridge with a credential fingerprint computed inside Node via the bridge credential loader. Version 0.2.0 has no identity endpoint.
- Validate decimal inputs, fresh BBO, spread, worst limit slippage, rounded preview, IOC mapping and risk. Require two explicit live switches. Lock and persist reservations before dispatch. Charge full risk for partial or unknown fills and retain uncertain slots until reconciliation.
- Bound feed queues and print history, reconnect with jitter, and stop on deadline or signal. Expose passive, trigger and tight-spread strategies with count and cooldown limits.

## Acceptance and tests
- Reject mismatches, unsupported time in force, stale feeds, unowned cancels and breaches of $100 per order, $250 rolling hour, $500 UTC day or three outstanding orders.
- Exercise parsing, strategies, accounting, CLI and all ten real SDK write paths offline against local HTTP fixtures. Verify signatures and installed attribution defaults. Isolate opt-in public checks from credentials.
- Run formatting, checks, build, lint, offline and gated live tests, scan the Cargo archive and smoke-test its CLI and library in isolation. Record observed results and limitations.
