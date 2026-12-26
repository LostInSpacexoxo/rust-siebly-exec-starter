import { existsSync } from 'node:fs'
import { resolve } from 'node:path'

export const dir = resolve(process.env.SIEBLY_BRIDGE_DIR || '.')
if (!process.env.SIEBLY_BRIDGE_DIR || !existsSync(resolve(dir, 'dist/cli.js'))) {
  console.error('Set SIEBLY_BRIDGE_DIR to a built siebly-sdk-bridge checkout (see README).')
  process.exit(1)
}

export const venues = [
  'binance',
  'bybit',
  'okx',
  'bitget',
  'gateio',
  'kucoin',
  'coinbase',
  'kraken',
  'htx',
  'hyperliquid',
]
export const symbol = (venue) =>
  'BTC/' + (venue === 'hyperliquid' ? 'USDC' : ['kraken', 'coinbase'].includes(venue) ? 'USD' : 'USDT')
export const cli = resolve(process.env.CARGO_TARGET_DIR || 'target', 'debug/siebly-exec')
