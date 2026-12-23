import { createHash } from 'node:crypto'
import { isDeepStrictEqual } from 'node:util'
import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from 'node:fs'
import { fileURLToPath } from 'node:url'

const { GITHUB_RUN_NUMBER, GITHUB_RUN_ATTEMPT } = process.env

// Keep the three numeric components within the Windows version field bounds.
// Reserve 64 attempts per workflow run. Roll over to a new minor every 1000 runs.
const run = Number(GITHUB_RUN_NUMBER)
const attempt = Number(GITHUB_RUN_ATTEMPT)
const minor = 6 + Math.floor(run / 1000)
if (
  !Number.isInteger(run) ||
  run < 1 ||
  minor > 65535 ||
  !Number.isInteger(attempt) ||
  attempt < 1 ||
  attempt > 64
) {
  throw new Error('Invalid Autobuild run number or attempt')
}
const version = `2.${minor}.${(run % 1000) * 64 + attempt}`

const signed = !!process.env.TAURI_SIGNING_PUBLIC_KEY

function channel() {
  const repository = process.env.GITHUB_REPOSITORY
  const pubkey = process.env.TAURI_SIGNING_PUBLIC_KEY?.trim()
  if (!/^[a-zA-Z0-9-]+\/[a-zA-Z0-9_][a-zA-Z0-9_.-]*$/.test(repository))
    throw new Error('Expected a repository')
  if (!signed) return { repository }
  if (!pubkey) throw new Error('Invalid Tauri public key')
  const encoded = Buffer.from(pubkey, 'base64')
  const lines = encoded.toString('utf8').trim().split(/\r?\n/)
  const key = Buffer.from(lines[1] ?? '', 'base64')
  if (
    encoded.toString('base64') !== pubkey ||
    lines.length !== 2 ||
    !lines[0].startsWith('untrusted comment: minisign public key') ||
    key.length !== 42 ||
    key.toString('ascii', 0, 2) !== 'Ed'
  ) {
    throw new Error('Invalid Tauri public key')
  }
  const endpoint = `https://raw.githubusercontent.com/${repository}/refs/heads/autobuild-updates/latest.json`
  return { repository, updater: { pubkey, endpoints: [endpoint] } }
}

function configure() {
  const { repository, updater } = channel()
  const script = fileURLToPath(
    new URL('../release-version.mjs', import.meta.url),
  )
  execFileSync(process.execPath, [script, version], { stdio: 'inherit' })
  const path = 'src-tauri/tauri.conf.json'
  const config = JSON.parse(readFileSync(path))
  if (updater) {
    Object.assign(config.plugins, { updater, autobuild: { repository } })
  } else {
    delete config.plugins.updater
    delete config.plugins.autobuild
  }
  writeFileSync(path, JSON.stringify(config, null, 2))
}

const targets = [
  'x86_64-pc-windows-msvc',
  'aarch64-pc-windows-msvc',
  'x86_64-apple-darwin',
  'aarch64-apple-darwin',
  'x86_64-unknown-linux-gnu',
  'aarch64-unknown-linux-gnu',
  'armv7-unknown-linux-gnueabihf',
]

function packages(target) {
  if (!targets.includes(target)) throw new Error('Unknown bundle target')
  const arch = target.split('-')[0]
  const label = { x86_64: 'x64', aarch64: 'arm64', armv7: 'armv7' }[arch]
  const name = `clash-${version}-${label}`
  if (target.includes('windows')) {
    return [
      {
        dir: 'nsis',
        suffix: `_${version}_${label}-setup.exe`,
        name: `${name}-setup.exe`,
        platform: `windows-${arch}-nsis`,
      },
    ]
  }
  if (target.includes('linux')) {
    const deb = { x86_64: 'amd64', aarch64: 'arm64', armv7: 'armhf' }[arch]
    const rpm = arch === 'armv7' ? 'armhfp' : arch
    return [
      {
        dir: 'deb',
        suffix: `_${version}_${deb}.deb`,
        name: `${name}.deb`,
        platform: `linux-${arch}-deb`,
      },
      {
        dir: 'rpm',
        suffix: `-${version}-1.${rpm}.rpm`,
        name: `${name}.rpm`,
        platform: `linux-${arch}-rpm`,
      },
    ]
  }
  const suffix = arch === 'aarch64' ? 'aarch64' : 'x64'
  const dmg = {
    dir: 'dmg',
    suffix: `_${version}_${suffix}.dmg`,
    name: `${name}.dmg`,
  }
  if (!signed) return [dmg]
  return [
    dmg,
    {
      dir: 'dmg',
      suffix: `_${version}_${suffix}.app.tar.gz`,
      name: `${name}.app.tar.gz`,
      platform: `darwin-${arch}-app`,
    },
  ]
}

function receipt(target) {
  const checksums = {}
  for (const { name } of packages(target)) {
    const path = `staging/${target}/${name}`
    const stat = lstatSync(path)
    if (!stat.isFile() || stat.size === 0)
      throw new Error(`Invalid package ${name}`)
    checksums[name] = createHash('sha256')
      .update(readFileSync(path))
      .digest('hex')
  }
  return { ...channel(), version, target, checksums }
}

function collect(target) {
  const { plugins, version: builtVersion } = JSON.parse(
    readFileSync('src-tauri/tauri.conf.json'),
  )
  const { repository, updater } = channel()
  if (
    version !== builtVersion ||
    !isDeepStrictEqual(
      plugins.autobuild,
      updater ? { repository } : undefined,
    ) ||
    !isDeepStrictEqual(plugins.updater, updater)
  )
    throw new Error('Build channel mismatch')
  const bundles = packages(target)
  const output = `staging/${target}`
  mkdirSync('staging', { recursive: true })
  mkdirSync(output)
  for (const { dir, suffix, name } of bundles) {
    const base = `target/${target}/release/bundle/${dir}`
    const sources = readdirSync(base).filter((file) => file.endsWith(suffix))
    if (sources.length !== 1)
      throw new Error(`Expected exactly one bundle ending in ${suffix}`)
    const [source] = sources
    copyFileSync(`${base}/${source}`, `${output}/${name}`)
  }
  writeFileSync(`${output}/build.json`, JSON.stringify(receipt(target)))
}

function prepareAssets() {
  for (const target of targets) {
    const collected = JSON.parse(readFileSync(`staging/${target}/build.json`))
    if (!isDeepStrictEqual(collected, receipt(target)))
      throw new Error(`Build receipt mismatch for ${target}`)
  }
  mkdirSync('release-assets')
  for (const target of targets) {
    for (const { name } of packages(target)) {
      copyFileSync(`staging/${target}/${name}`, `release-assets/${name}`)
    }
  }
}

function sign() {
  if (
    !process.env.TAURI_SIGNING_PRIVATE_KEY ||
    process.env.TAURI_SIGNING_PRIVATE_KEY_PATH
  ) {
    throw new Error('Expected a Tauri private key in the signing environment')
  }
  prepareAssets()
  const tauri = fileURLToPath(import.meta.resolve('@tauri-apps/cli/tauri.js'))
  const signFile = (path) =>
    execFileSync(process.execPath, [tauri, 'signer', 'sign', path], {
      stdio: 'ignore',
    })
  for (const { name } of files) signFile(`release-assets/${name}`)
  const signatures = files.map(({ name }) =>
    readFileSync(`release-assets/${name}.sig`, 'utf8').trim(),
  )
  writeFileSync(metadata, JSON.stringify(payload(signatures)), { flag: 'wx' })
  signFile(metadata)
}

const metadata = 'staging/manifest.json'
const files = targets.flatMap(packages)

// Canonical bytes for the detached manifest signature. All values are ASCII
// and all objects use sorted keys, including the platform map.
function payload(signatures) {
  const { repository } = channel()
  const platforms = {}
  for (const [i, { name, platform }] of files.entries()) {
    const signature = signatures[i]
    const url = `https://github.com/${repository}/releases/download/autobuild-${version}/${name}`
    if (platform) platforms[platform] = { signature, url }
  }
  return {
    platforms: Object.fromEntries(
      Object.keys(platforms)
        .sort()
        .map((key) => [key, platforms[key]]),
    ),
    repository,
    version,
  }
}

function manifest() {
  channel()
  const verifier = fileURLToPath(
    new URL('./verify/Cargo.toml', import.meta.url),
  )
  const signatures = execFileSync(
    'cargo',
    [
      'run',
      '--release',
      '--locked',
      '--quiet',
      '--manifest-path',
      verifier,
      '--',
      ...files.map(({ name }) => `release-assets/${name}`),
      metadata,
    ],
    { encoding: 'utf8' },
  )
    .trim()
    .split(/\r?\n/)
  const manifestSignature = signatures.pop()
  if (signatures.length !== files.length)
    throw new Error('Incomplete verification')

  const verified = payload(signatures)
  if (JSON.stringify(verified) !== readFileSync(metadata, 'utf8'))
    throw new Error('Signed manifest mismatch')
  writeFileSync(
    'latest.json',
    JSON.stringify({ ...verified, manifestSignature }, null, 2),
    { flag: 'wx' },
  )
}

const [, , command] = process.argv
if (
  ['sign', 'manifest', 'installers'].includes(command) &&
  process.env.GITHUB_REF !== 'refs/heads/dev'
) {
  throw new Error('Autobuild publishing requires refs/heads/dev')
}
if (
  command !== 'sign' &&
  (process.env.TAURI_SIGNING_PRIVATE_KEY ||
    process.env.TAURI_SIGNING_PRIVATE_KEY_PATH ||
    process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD)
) {
  throw new Error('Signing credentials must be scoped to the sign step')
}
if (['sign', 'manifest'].includes(command) && !signed)
  throw new Error('Expected a Tauri public key')
if (command === 'installers') {
  if (signed) throw new Error('Signed builds require verification')
  prepareAssets()
  console.log(version)
} else if (command === 'version') {
  console.log(version)
} else if (command === 'configure') {
  configure()
} else if (command === 'collect') {
  collect(process.argv[3])
} else if (command === 'sign') {
  sign()
} else if (command === 'manifest') {
  manifest()
} else {
  throw new Error('Unknown Autobuild command')
}
