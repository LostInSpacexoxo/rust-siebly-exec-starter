// Test-only Node preload. Keep the SDK's signing, serialization and HTTP adapter.
// Block other connections before loading the SDKs.
import { createRequire } from 'node:module'
import { pathToFileURL } from 'node:url'
import { join } from 'node:path'
const root = process.env.SIEBLY_BRIDGE_DIR
await import(pathToFileURL(join(root, 'test/offline.mjs')))
const require = createRequire(join(root, 'package.json'))
const axiosES = (await import(pathToFileURL(join(root, 'node_modules/axios/index.js')))).default
for (const axios of new Set([axiosES, require('axios')])) {
  const http = axios.getAdapter('http')
  axios.defaults.adapter = (config) => {
    const url = new URL(config.url, config.baseURL)
    return http({
      ...config,
      baseURL: undefined,
      url: process.env.FIXTURE_URL + url.pathname + url.search,
      maxRedirects: 0,
      proxy: false,
    })
  }
}
// Exercise the bridge's built-in HTTP fallback for WS-first channels.
const offline = () => {
  throw Error('offline WebSocket')
}
require('binance').WebsocketClient.prototype.subscribeSpotTrades = offline
require('bybit-api').WebsocketClient.prototype.subscribeV5 = offline
for (const name of ['gateio-api', 'coinbase-api', 'bitget-api', '@siebly/hyperliquid-api']) {
  const sdk = await import(pathToFileURL(join(root, 'node_modules', name, 'dist/mjs/index.js')))
  if (name === 'bitget-api') sdk.WebsocketClientV2.prototype.subscribeTopic = offline
  else sdk.WebsocketClient.prototype.subscribe = offline
}
if (process.env.FIXTURE_PID) {
  const { writeFileSync } = await import('node:fs')
  writeFileSync(process.env.FIXTURE_PID, String(process.pid))
}
