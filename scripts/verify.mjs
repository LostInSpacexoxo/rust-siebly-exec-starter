import { execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { tmpdir } from 'node:os'
import assert from 'node:assert/strict'

const root = mkdtempSync(join(tmpdir(), 'exec-package-'))
const name = 'rust-siebly-exec-starter'
const folder = name + '-0.1.0'
const archive = resolve(process.env.CARGO_TARGET_DIR || 'target', 'package', folder + '.crate')
const run = (bin, args, options = {}) =>
  execFileSync(bin, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], ...options })
const forbidden = [
  /\/(?:workspace|home|Users|root|tmp|private|var\/folders)(?:\/|\b)|[A-Z]:[\\/](?:Users|Documents)/i,
  /-----BEGIN [^-]*PRIVATE KEY-----|\b(?:gh[pousr]_[\w]{20,}|github_pat_\w+|AKIA[A-Z0-9]{16}|sk-[\w-]{25,})/,
  /(?:api[_-]?(?:secret|key|passphrase)|password|private[_-]?key|token)\s*["']?\s*[:=]\s*["'][^"'\n]{6,}["']/i,
  /https?:\/\/[^/\s]+:[^/\s]+@|Bearer\s+[\w.-]{16,}/i,
]
try {
  run('cargo', ['package', '--locked', '--allow-dirty', '--no-verify'])
  const files = run('tar', ['-tzf', archive]).trim().split('\n')
  for (const file of files) {
    assert.ok(file.startsWith(folder + '/') && !file.includes('..'), 'invalid archive path')
    const data = run('tar', ['-xOzf', archive, file])
    assert.ok(
      !forbidden.some((re) => re.test(file + '\n' + data)),
      'private path or possible secret in ' + file,
    )
  }
  console.log('Scanned', files.length, 'archive entries')
  run('tar', ['-xzf', archive, '-C', root])
  const dir = join(root, folder)
  const options = {
    cwd: root,
    env: {
      ...process.env,
      CARGO_TARGET_DIR: join(root, 'build'),
      CARGO_PROFILE_DEV_DEBUG: '0',
      CARGO_INCREMENTAL: '0',
    },
  }
  run('cargo', ['install', '--quiet', '--path', dir, '--locked', '--debug', '--root', root], options)
  assert.match(run(join(root, 'bin/siebly-exec'), ['--help'], options), /run-strategy/)
  mkdirSync(join(root, 'src'))
  writeFileSync(
    join(root, 'Cargo.toml'),
    `[package]
name = "consumer"
version = "0.0.0"
edition = "2024"
[dependencies]
${name} = { path = "./${folder}" }
`,
  )
  writeFileSync(
    join(root, 'src/main.rs'),
    'use rust_siebly_exec_starter::Bridge; fn main(){ Bridge::connect("http://127.0.0.1:8765").unwrap(); }',
  )
  run('cargo', ['run', '--quiet', '--offline'], options)
  console.log('PASS isolated CLI help and Rust consumer')
} finally {
  rmSync(root, { recursive: true, force: true })
}
