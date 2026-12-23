import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'

import { resolveServiceRelease } from './service-release.mjs'

test('Windows ships the patched service matching the IPC client', () => {
  const cargo = readFileSync(
    new URL('../src-tauri/Cargo.toml', import.meta.url),
    'utf8',
  )
  const release = resolveServiceRelease(
    cargo,
    'x86_64-pc-windows-msvc',
    'win32',
  )
  assert.equal(
    release.digest,
    'sha256:eb245d8d88061d3e546918904b4c93eca9c6c8e6cfb5e71b7b0c282d6ee09d59',
  )
  assert.equal(
    release.archiveFile,
    'clash-verge-service-ipc-v2.8.2-x86_64-pc-windows-msvc.zip',
  )
})

test('only verified Stable archives can produce the bundled core', async () => {
  const { resolveStableRelease, verifyArchive } = await import(
    './service-release.mjs'
  )
  const stable = {
    tag_name: 'v1.19.35',
    draft: false,
    prerelease: false,
    assets: [
      {
        name: 'mihomo-windows-amd64-v2-v1.19.35.zip',
        digest:
          'sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad',
      },
    ],
  }
  const resolve = (release) =>
    resolveStableRelease(release, 'mihomo-windows-amd64-v2', 'zip')
  const asset = resolve(stable)
  assert.equal(
    asset.downloadURL,
    'https://github.com/MetaCubeX/mihomo/releases/download/v1.19.35/mihomo-windows-amd64-v2-v1.19.35.zip',
  )
  verifyArchive(Buffer.from('abc'), asset.digest)
  assert.throws(() => verifyArchive(Buffer.from('abd'), asset.digest))
  assert.throws(() => resolve({ ...stable, prerelease: true }))
  assert.throws(() => resolve({ ...stable, assets: [] }))
  assert.throws(() => resolve({ ...stable, tag_name: 'alpha-12345' }))
})

test('development service requires explicit consent to modify the shared system service', async () => {
  const { prepareDevRuntime } = await import('./dev.mjs')
  const ensureService = async () => 'local-fixture'
  await assert.rejects(
    prepareDevRuntime('service', { ensureService }),
    /--replace-system-service/,
  )
  const optedIn = await prepareDevRuntime('service', {
    ensureService,
    replaceSystemService: true,
  })
  assert.equal(optedIn.serviceDirectory, 'local-fixture')
})
