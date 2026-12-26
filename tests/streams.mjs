import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { createServer } from 'node:http'
import assert from 'node:assert/strict'
import { cli } from '../scripts/bridge.mjs'

// Force split frames, replay across connections and a comment-only stall.
const attempts = new Map()
const server = createServer((req, res) => {
  const exchange = new URL(req.url, 'http://127.0.0.1').searchParams.get('exchange')
  const count = 1 + (attempts.get(exchange) || 0)
  attempts.set(exchange, count)
  res.writeHead(200, { 'content-type': 'text/event-stream' })
  const msg = { market: 'spot', exchange, symbol: 'BTC/USDT', ts: Date.now() }
  function frame(channel, data) {
    return 'event: market\r\ndata: ' + JSON.stringify({ ...msg, channel, data }) + '\r\n\r\n'
  }
  res.write(
    frame('trades', {
      tradeId: '77',
      price: '12',
      quantity: '2',
      timestamp: '1700000000000.1',
      side: 'sell',
    }),
  )
  if (count === 1) return res.end()
  const bbo = frame('bbo', { bidPrice: '12', askPrice: '12.01', bidSize: '1', askSize: '1' })
  res.write(bbo.slice(0, 20))
  setImmediate(() => res.write(bbo.slice(20)))
  const timer = setInterval(() => res.write(': keepalive\n\n'), 250)
  res.on('close', () => clearInterval(timer))
})
server.listen(0, '127.0.0.1')
await once(server, 'listening')
try {
  const child = spawn(
    cli,
    [
      'watch',
      '--bridge',
      'http://127.0.0.1:' + server.address().port,
      '--exchange',
      'binance,okx',
      '--duration',
      '8',
      '--format',
      'ndjson',
    ],
    { env: { PATH: process.env.PATH }, timeout: 12000 },
  )
  let output = ''
  child.stdout.on('data', (data) => (output += data))
  const [code] = await once(child, 'close')
  assert.equal(code, 0)
  const events = output
    .trim()
    .split('\n')
    .map((line) => JSON.parse(line))
  for (const venue of ['binance', 'okx']) {
    const rows = events.filter((e) => e.instrument.exchange === venue)
    assert.equal(rows.filter((e) => e.event === 'trade').length, 1)
    assert.ok(rows.some((e) => e.event === 'bbo'))
    assert.ok(rows.some((e) => e.event === 'reconnecting' && e.stale))
    assert.ok(attempts.get(venue) >= 3)
  }
  console.log('PASS multiple feeds, reconnect, deduplication and stale detection')
} finally {
  server.close()
  server.closeAllConnections()
}
