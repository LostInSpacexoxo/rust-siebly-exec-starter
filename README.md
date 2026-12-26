# rust-siebly-exec-starter 0.1.0

**Hyperliquid live-write disclosure** — `@siebly/hyperliquid-api` 1.1.0 sets referral code **SIEBLY** and may request main-wallet approval of a **0.1% builder fee**. This applies to live writes, including cancellation. Previews never request approval.

```sh
cargo add --git https://github.com/LostInSpacexoxo/rust-siebly-exec-starter rust-siebly-exec-starter
```

This Tokio library and `siebly-exec` CLI turn a stream of best bids and offers (BBO) into bounded limit-order decisions. Watch trade prints, preview rounded orders, or run a small strategy against a local [siebly-sdk-bridge](https://github.com/LostInSpacexoxo/siebly-sdk-bridge). **All commands default to dry-run.** The starter uses the Siebly SDKs because they are easy to use. They provide request signing, WebSocket reconnect handling and typed TypeScript requests to the bridge. Rust handles feed freshness, execution policy, reservations and ownership. No telemetry or install hooks.

## Install and try it

Use Rust 1.89+ with Cargo, Node.js 20+, npm and Git. The CLI and durable journal target Unix systems with a local filesystem. Install the CLI separately from the library.

```sh
cargo install --locked --git https://github.com/LostInSpacexoxo/rust-siebly-exec-starter rust-siebly-exec-starter
git clone https://github.com/LostInSpacexoxo/siebly-sdk-bridge
export SIEBLY_BRIDGE_DIR="$PWD/siebly-sdk-bridge"
(cd "$SIEBLY_BRIDGE_DIR" && npm ci --ignore-scripts && npm run build)
siebly-exec --help
siebly-exec watch --managed --exchange binance,bybit --symbol BTC/USDT --duration 10
siebly-exec run-strategy --managed --strategy passive --side buy --quantity 0.0002 --format ndjson
```

Or run from a source checkout with `cargo run --` in place of `siebly-exec`. From a checkout, `cargo run --example passive` starts a temporary bridge. This is the actual output of a keyless run on 2026-12-26.

```json
{"dryRun":true,"order":{"exchange":"binance","market":"spot","symbol":"BTC/USDT","side":"buy","price":"49401.05","quantity":"0.0002","timeInForce":"GTC"},"notionalUsd":"9.88021","orderId":null}
```

To share an existing bridge, start it in a separate terminal. Keep public sessions keyless.

```sh
node "$SIEBLY_BRIDGE_DIR/dist/cli.js" --http --host 127.0.0.1 --port 8765
```

```sh
cargo run --example watch
siebly-exec watch --bridge http://127.0.0.1:8765 --exchange kraken --symbol BTC/USD --format ndjson --duration 10
siebly-exec watch --exchange hyperliquid --market perp --symbol BTC/USDC --bbo-only --duration 10
siebly-exec preview --side buy --price 49000 --quantity 0.0002
siebly-exec limit --side buy --price 49000 --quantity 0.0002
siebly-exec ioc --side buy --price 49000 --quantity 0.0002
siebly-exec run-strategy --strategy trigger --trigger 49000 --side buy --quantity 0.0002 --duration 60
siebly-exec run-strategy --strategy spread-ioc --spread-bps 5 --side buy --quantity 0.0002 --cooldown 10 --max-executions 2
```

Prices above are examples. A moved market, instrument minimum or guard can reject them. The default instrument is Binance spot BTC/USDT. Use a venue-native quote such as BTC/USD for Coinbase or Kraken spot and BTC/USDC for Hyperliquid. The CLI accepts `spot` and `perp` and translates perpetual subscriptions to the bridge's `linear` spelling. Quantities are in base units. Use plain positive decimals.

The default bridge origin is loopback port 8765. If that server requires authentication, set `SIEBLY_BRIDGE_TOKEN` in its environment and the client's environment. Rust sends bridge authentication only to the loopback origin, with redirects and proxies disabled. Existing bridges support public feeds and simulation. The default table and `--format ndjson` write to stdout. Diagnostics go to stderr. `--duration` defaults to 30 seconds (1–86400), including startup. SIGINT, SIGTERM and deadlines stop subscriptions and shut down managed children with a four-second grace period.

## Strategy contract

Call `Bridge::subscribe` with up to 32 distinct instruments. Each feed has its own reconnect loop with jittered exponential delays up to 16 seconds. The shared channel holds 128 events and applies backpressure. Drop the receiver to stop. The parser handles fragmented SSE, ready events, keepalive comments and recoverable upstream errors. Five seconds without a fresh BBO triggers reconnection even if trades or keepalives continue. Each subscription remembers the last 4,096 trade IDs across reconnects. A polling venue can replay history or miss trades between polls. The bridge timestamp measures feed freshness, while trade timestamps preserve fractional venue milliseconds.

Implement `Strategy::on_event` or use `Starter`. Send its output through `Bridge::preview` or `Bridge::place` with the matching BBO event. The Rust examples show the loop. The starter evaluates only fresh BBOs and counts each emitted intent toward its maximum, including rejected intents. The CLI stops on a placement error.

| Strategy | Decision |
| --- | --- |
| `passive` | GTC buy at the bid or sell at the ask. Each decision is a new limit. It does not replace previous orders or guarantee maker status. |
| `trigger` | GTC at the opposite touch when the ask is at or below a buy target or the bid is at or above a sell target. |
| `spread-ioc` | IOC at the opposite touch when the spread fits the threshold (1–25 basis points). |

## Live boundary and recovery

- A write requires **all three** CLI options `--managed --live --confirm`. In Rust, a scoped `Bridge::managed` requires `Some(Live::confirm(true, true)?)` to arm writes. The managed child binds to an ephemeral loopback port with a random bearer credential.
- Only the bridge's credential loader reads exchange variables. Use its [SDK and credential table](https://github.com/LostInSpacexoxo/siebly-sdk-bridge#sdks-and-credentials) and a trusted, built checkout. Never put keys in flags or request bodies. The supervisor imports the 0.2.0 loader inside Node to fingerprint the exact credential set, venue and market. The journal stores the SHA-256 digest. Rotation changes ownership. The stock HTTP API has no credential identity endpoint, so a pre-existing server cannot authorize live writes here.
- The guard rejects crossed books, spreads above 25 bps of midpoint, future or five-second-old quotes, and limits more than 20 bps adverse to the opposite best price. This bounds worst limit slippage, without promising depth or a fill. It checks the rounded preview and validates the venue's explicit IOC mapping. An unsupported or downgraded IOC fails. The bridge rechecks risk and open orders at placement. Prices may move in transit.
- Limits are **$100 per order, $250 per rolling hour, $500 per UTC day and three open or pending orders** across the local journal. USD, USDT and USDC are counted at parity. Buys reserve the rounded preview risk. Sells reserve $100 because the bridge can raise its sell reference to a newer bid. These are submission limits. Execution proceeds, fees and other accounts are outside the journal.
- Keep a single stable, private `$HOME/.siebly-exec` directory. The process locks the journal and syncs an atomic replacement of `orders.json` before sending. A busy or unreadable journal blocks execution. Separate homes or machines do not share limits. Do not delete, edit or reset the ledger to retry a write.
- Preview a cancellation with `siebly-exec cancel-owned --managed --exchange binance --symbol BTC/USDT --order-id "$ORDER_ID"` using an ID returned by this tool. Even the simulation verifies the credential binding and exact instrument locally. A live cancellation additionally requires both confirmation switches and the bridge's unique open-order match.
- A receipt proves submission only. Partial fills and cancelled orders keep the full time-window charge. Only a definite pre-submission refusal releases a reservation. Unknown submissions and cancellations remain pending, without automatic retries. Reconcile against the venue before taking further action. Version 0.2.0 has no definitive terminal fill lookup. This starter retains submitted slots, including acknowledged IOC and filled orders, until a confirmed owned cancellation. If no such cancellation is possible, those slots remain blocked. There is no automatic recovery or reset command.

## SDK attribution

Observed on local HTTP fixtures with bridge 0.2.0. The order tests use spot except for Hyperliquid perpetuals. The SDKs set these fields through their own clients. Rust supplies no broker overrides or custom order IDs.

| Venue | Installed npm package | Source | Observed order attribution |
| --- | --- | --- | --- |
| gateio | [gateio-api 1.8.0](https://www.npmjs.com/package/gateio-api) | [GitHub](https://github.com/sieblyio/gateio-api) | `X-Gate-Channel-Id=gateapinode` |
| kucoin | [kucoin-api 2.8.0](https://www.npmjs.com/package/kucoin-api) | [GitHub](https://github.com/sieblyio/kucoin-api) | `KC-API-PARTNER=NODESDK` and partner signature |
| coinbase | [coinbase-api 1.5.0](https://www.npmjs.com/package/coinbase-api) | [GitHub](https://github.com/sieblyio/coinbase-api) | `cbnode/` user agent and `cbnode` client ID prefix |
| hyperliquid | [@siebly/hyperliquid-api 1.1.0](https://www.npmjs.com/package/@siebly/hyperliquid-api) | [GitHub](https://github.com/sieblyio/hyperliquid-api) | `setReferrer` with `SIEBLY`, builder `0x72f1ad41b790228c4bc4c08eb1e007bf6e4448c2`, `f=100` |
| kraken | [@siebly/kraken-api 1.3.0](https://www.npmjs.com/package/@siebly/kraken-api) | [GitHub](https://github.com/sieblyio/kraken-api) | `broker=AA56 N84G TOOP ELJQ` |
| htx | [@siebly/htx-api 1.2.0](https://www.npmjs.com/package/@siebly/htx-api) | [GitHub](https://github.com/sieblyio/htx-api) | `channel_code=AA8568bd0c` and matching client ID prefix |
| binance | [binance 3.8.0](https://www.npmjs.com/package/binance) | [GitHub](https://github.com/sieblyio/binance) | `newClientOrderId` prefix `x-C5MUFJUJ` |
| bybit | [bybit-api 4.10.1](https://www.npmjs.com/package/bybit-api) | [GitHub](https://github.com/sieblyio/bybit-api) | `x-referer=bybitapinode` |
| okx | [okx-api 3.3.1](https://www.npmjs.com/package/okx-api) | [GitHub](https://github.com/sieblyio/okx-api) | `tag=159881cb7207BCDE` |
| bitget | [bitget-api 3.4.0](https://www.npmjs.com/package/bitget-api) | [GitHub](https://github.com/sieblyio/bitget-api) | `X-CHANNEL-API-CODE=hbnni` |

## Development

Build the bridge checkout as above. The first Cargo build downloads dependencies. The npm scripts use the native toolchain and require no root npm install.

```sh
npm run typecheck
npm run build
npm run lint
npm test
RUN_LIVE_TESTS=1 npm run test:live
npm run verify:package
```

Offline tests use Cargo offline mode and the bridge's MIT test fixture for external TCP blocking. The Node preload redirects SDK HTTP requests to local servers and forces WebSocket fallback to polling. Runtime-generated fixture credentials exist only for those tests. Attribution expectations draw on the bridge's [wire tests](https://github.com/LostInSpacexoxo/siebly-sdk-bridge/blob/main/test/sdk-wire.test.mjs). The gated public check starts a separate dry bridge with only PATH and requires a valid spot BBO from each venue. Package verification requires tar and scans the Cargo archive before installing and compiling a temporary consumer.

MIT licensed. See the [test report](https://github.com/LostInSpacexoxo/rust-siebly-exec-starter/blob/main/docs/test-report.md) for the tested bridge revision and coverage.
