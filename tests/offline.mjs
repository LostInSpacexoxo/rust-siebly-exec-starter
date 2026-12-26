import assert from 'node:assert/strict'
import { generateKeyPairSync, randomBytes } from 'node:crypto'
import { mkdtempSync, rmSync, readFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { dir, cli, venues, symbol } from '../scripts/bridge.mjs'
import { upstream } from './upstream.mjs'

const random = () => randomBytes(32).toString('base64')
function fixtures(venue) {
  const values = {}
  for (const prefix of [venue.toUpperCase(), ...(venue === 'kraken' ? ['KRAKEN_FUTURES'] : [])]) {
    for (const suffix of ['API_KEY', 'API_SECRET', 'API_PASSPHRASE']) values[prefix + '_' + suffix] = random()
  }
  if (venue === 'coinbase')
    values.COINBASE_API_SECRET = generateKeyPairSync('ec', { namedCurve: 'prime256v1' }).privateKey.export({
      type: 'sec1',
      format: 'pem',
    })
  if (venue === 'hyperliquid') values.HYPERLIQUID_PRIVATE_KEY = '0x' + randomBytes(32).toString('hex')
  if (venue === 'htx') values.HTX_ACCOUNT_ID = String(randomBytes(3).readUIntBE(0, 3))
  return values
}

async function invoke(env, args, success = true) {
  const child = spawn(cli, args, { env, timeout: 14000, killSignal: 'SIGKILL' })
  let out = '',
    err = ''
  child.stdout.on('data', (data) => (out += data))
  child.stderr.on('data', (data) => (err += data))
  const [code] = await once(child, 'close')
  assert.equal(code === 0, success, err || 'unexpected CLI exit ' + code)
  if (args.includes('--live')) assert.ok(err.includes('0.1% builder fee'))
  return out.trim()
}

async function checkSignal(env, base, signal) {
  const file = join(env.HOME, signal)
  const child = spawn(cli, ['watch', ...base, '--bbo-only'], {
    env: { ...env, FIXTURE_PID: file },
    timeout: 12000,
  })
  const done = once(child, 'close')
  await Promise.race([once(child.stdout, 'data'), done])
  const pid = Number(readFileSync(file))
  child.kill(signal)
  assert.equal((await done)[0], 0)
  assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' })
}

async function test(venue) {
  const state = { writes: 0, paths: [] }
  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1')
    state.paths.push(req.method + ' ' + url.pathname)
    let raw = ''
    for await (const data of req) raw += data
    try {
      const body = raw.startsWith('{') ? JSON.parse(raw) : Object.fromEntries(new URLSearchParams(raw))
      const result = upstream(venue, state, url.pathname, req.method, req.headers, {
        ...Object.fromEntries(url.searchParams),
        ...body,
      })
      if (state.disconnect && req.method === 'POST' && url.pathname.endsWith('/order')) return res.destroy()
      res.setHeader('content-type', 'application/json')
      res.end(JSON.stringify(result))
    } catch (e) {
      state.failure = e
      res.writeHead(500).end()
    }
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const home = mkdtempSync(join(tmpdir(), 'exec-offline-'))
  const env = {
    PATH: process.env.PATH,
    HOME: home,
    SIEBLY_BRIDGE_DIR: dir,
    FIXTURE_URL: 'http://127.0.0.1:' + server.address().port,
    NODE_OPTIONS: '--import=' + new URL('./redirect.mjs', import.meta.url).href,
    ...fixtures(venue),
  }
  const base = [
    '--exchange',
    venue,
    '--symbol',
    symbol(venue),
    '--market',
    venue === 'hyperliquid' ? 'perp' : 'spot',
    '--managed',
    '--duration',
    '6',
    '--format',
    'ndjson',
  ]
  const order = ['--side', 'buy', '--price', '100', '--quantity', '0.2']
  const live = ['--live', '--confirm']
  try {
    const action = venue === 'binance' ? 'limit' : 'ioc'
    const result = JSON.parse(await invoke(env, [action, ...base, ...order, ...live]))
    assert.equal(result.dryRun, false)
    assert.equal(result.orderId, '42')
    assert.equal(result.order.timeInForce, action === 'limit' ? 'GTC' : 'IOC')
    assert.equal(state.writes, 1)
    if (venue === 'hyperliquid') assert.ok(state.referral)
    const events = (await invoke(env, ['watch', ...base.map((x) => (x === '6' ? '4' : x))]))
      .split('\n')
      .map((row) => JSON.parse(row))
    assert.ok(
      events.some((e) => e.event === 'bbo'),
      'missing BBO',
    )
    assert.equal(
      events.filter((e) => e.event === 'trade' && e.trade.tradeId === '17').length,
      1,
      'expected one print',
    )
    if (venue === 'binance') {
      await checkSignal(env, base, 'SIGINT')
      await checkSignal(env, base, 'SIGTERM')
      const cancel = ['cancel-owned', ...base, '--order-id', '42']
      await invoke({ ...env, ...fixtures(venue) }, [...cancel, ...live], false)
      assert.ok(JSON.parse(await invoke(env, cancel)).dryRun)
      assert.equal(state.writes, 1)
      assert.ok(JSON.parse(await invoke(env, [...cancel, ...live])).cancelled)
      assert.ok(state.cancelled)
      await invoke(env, [...cancel, ...live], false)
      const ledger = JSON.parse(readFileSync(join(home, '.siebly-exec', 'orders.json')))
      assert.equal(ledger.entries[0].state, 'Cancelled')
      assert.equal(Number(ledger.entries[0].reserved), 20)
      for (const cmd of ['limit', 'preview'])
        assert.ok(JSON.parse(await invoke(env, [cmd, ...base, ...order])).dryRun)
      assert.ok(
        JSON.parse(
          await invoke(env, [
            'run-strategy',
            ...base,
            '--side',
            'buy',
            '--quantity',
            '0.2',
            '--strategy',
            'passive',
          ]),
        ).dryRun,
      )
      await invoke(env, ['limit', ...base, ...order, '--live'], false)
      await invoke(env, ['limit', ...base, ...order, '--confirm'], false)
      await invoke(
        env,
        ['limit', ...base, ...order, ...live].filter((x) => x !== '--managed'),
        false,
      )
      assert.equal(state.writes, 2)
      const lastState = () =>
        JSON.parse(readFileSync(join(home, '.siebly-exec', 'orders.json'))).entries.at(-1).state
      state.open = Array(3).fill(state.open[0])
      await invoke(env, ['limit', ...base, ...order, ...live], false)
      assert.equal(lastState(), 'Rejected')
      state.open = []
      state.disconnect = true
      await invoke(env, ['limit', ...base, ...order, ...live], false)
      assert.equal(lastState(), 'Pending')
      assert.equal(state.writes, 3, 'must not retry a disconnected submission')
    }
    console.log(venue, 'PASS BBO, trade, signed SDK and attribution')
  } catch (e) {
    console.error(venue, [...new Set(state.paths)])
    throw state.failure || e
  } finally {
    server.close()
    server.closeAllConnections()
    rmSync(home, { force: true, recursive: true })
  }
}
const results = await Promise.allSettled([...venues.map(test), import('./streams.mjs')])
for (const r of results)
  if (r.status === 'rejected') {
    console.error(r.reason.message)
    process.exitCode = 1
  }
