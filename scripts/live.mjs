import { execFileSync, spawn } from 'node:child_process'
import { once } from 'node:events'
import { createInterface } from 'node:readline'

if (process.env.RUN_LIVE_TESTS !== '1') {
  console.error('Set RUN_LIVE_TESTS=1 to enable public network checks.')
  process.exit(1)
}
const { dir, venues, symbol, cli } = await import('./bridge.mjs')
execFileSync('cargo', ['build', '--locked'], { stdio: 'inherit' })
const env = { PATH: process.env.PATH }
const server = spawn(process.execPath, ['dist/cli.js', '--http', '--port', '0'], {
  cwd: dir,
  env,
  stdio: ['ignore', 'ignore', 'pipe'],
})
const closed = once(server, 'exit')
try {
  const [line] = await Promise.race([once(createInterface({ input: server.stderr }), 'line'), closed])
  const { url } = JSON.parse(line)
  await Promise.all(
    venues.map(async (venue) => {
      const child = spawn(
        cli,
        [
          'watch',
          '--bridge',
          url,
          '--exchange',
          venue,
          '--symbol',
          symbol(venue),
          '--format',
          'ndjson',
          '--duration',
          '16',
          '--bbo-only',
        ],
        { env },
      )
      let passed = false
      const exit = once(child, 'exit')
      for await (const row of createInterface({ input: child.stdout })) {
        const event = JSON.parse(row)
        if (event.event === 'bbo' && event.instrument.exchange === venue) {
          passed = true
          child.kill('SIGTERM')
          break
        }
      }
      await exit
      console.log(venue, passed ? 'PASS' : 'FAIL (no valid BBO)')
      if (!passed) process.exitCode = 1
    }),
  )
} finally {
  server.kill()
  const timer = setTimeout(() => server.kill('SIGKILL'), 3000)
  await closed
  clearTimeout(timer)
}
