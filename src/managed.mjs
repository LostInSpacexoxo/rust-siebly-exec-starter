// Evaluated in the bridge directory. Only the bridge loader reads venue secrets.
import { createHash, randomBytes } from 'node:crypto'
import { tracing } from './dist/config.js'

if (tracing()) process.exit(2)
for (const method of ['log', 'info', 'debug', 'warn', 'error', 'trace']) console[method] = () => {}
const [venue, market, mode] = process.argv.slice(1)
let binding = null
if (mode !== 'public') {
  const { credentials } = await import('./dist/orders/transport.js')
  const identity = credentials(venue, market)
  binding = createHash('sha256')
    .update(JSON.stringify([venue, market, identity]))
    .digest('hex')
}
const token = randomBytes(32).toString('hex')
process.env.SIEBLY_BRIDGE_TOKEN = token
process.stdout.write(JSON.stringify({ token, binding }) + '\n')
process.argv = [process.execPath, 'dist/cli.js', '--http', '--port', '0', '--max-open-orders', '3']
if (mode === 'live') process.argv.push('--live', '--exchanges', venue)
process.stdin.once('end', () => process.kill(process.pid, 'SIGTERM'))
process.stdin.resume()
await import('./dist/cli.js')
