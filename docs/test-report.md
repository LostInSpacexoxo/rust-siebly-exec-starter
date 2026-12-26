# Verification on 2026-12-26

Tested 0.1.0 on Linux with Rust 1.100.1, Node 24.22.1 and npm 11.21.1. Used an unmodified [siebly-sdk-bridge 0.2.0 checkout](https://github.com/LostInSpacexoxo/siebly-sdk-bridge/tree/bc27ec0033978ef827546d17da5390e83c169331). In that checkout, `npm ci --ignore-scripts`, `npm run build` and `node dist/cli.js openapi` passed. npm reported 11 moderate vulnerabilities in the bridge dependency tree. No dependency changes were made to the bridge.

| Check | Result |
| --- | --- |
| `npm run typecheck`, `npm run build`, `npm run lint` | Passed all Cargo targets, formatting and Clippy with warnings denied |
| `npm test` | Passed six Rust unit tests, local stream recovery and CLI tests, and all ten real bridge integrations |
| `env -u SIEBLY_BRIDGE_DIR npm test` | Exited 1 with setup instructions as required |
| `env -u RUN_LIVE_TESTS npm run test:live` | Exited 1 as required |
| `RUN_LIVE_TESTS=1 npm run test:live` | Passed all ten keyless spot BBO checks |
| `npm run verify:package` | Scanned 16 packed entries and passed isolated CLI help and Rust consumer checks |
| `cargo run --quiet --example watch`, `cargo run -q --example passive` | Received public events and a dry-run preview |

The public probe returned these lines in completion order.

```text
kraken PASS
kucoin PASS
okx PASS
bitget PASS
htx PASS
coinbase PASS
binance PASS
bybit PASS
gateio PASS
hyperliquid PASS
```

All signing tests used ephemeral fixture credentials and local HTTP servers. The tests inspected outgoing signature fields and SDK attribution, including Hyperliquid's signed referral and builder under a simulated existing approval. They exercised BBO, trades and a signed order on each venue, plus Binance partial-fill cancellation, credential mismatch, definite refusal, disconnected submission without retry, SIGINT and SIGTERM. They did not validate private requests against live exchanges. No real orders or cancellations were sent.
