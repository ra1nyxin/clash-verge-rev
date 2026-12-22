// Invoked by the opt-in Rust runtime configuration test, with two generated
// profiles and a local official Stable executable. No system proxy or TUN.
import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { mkdtemp, rm, utimes, writeFile } from 'node:fs/promises'
import { createServer, get } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as wait } from 'node:timers/promises'

assert.ok(
  process.env.MIHOMO_STABLE,
  'MIHOMO_STABLE must point to the official binary',
)
const secret = randomUUID()
const host = '127.0.0.1'
async function listen(server) {
  server.listen(0, host)
  await once(server, 'listening')
  return server.address().port
}

const counts = {}
let offline = false
const source = createServer(({ url }, response) => {
  counts[url] = (counts[url] ?? 0) + 1
  if (url === '/proxies' || url === '/rules') {
    if (offline) return response.writeHead(503).end()
    return response.end(
      url === '/proxies'
        ? 'proxies: [{name: shared, type: direct}]'
        : 'payload:\n  - example.org\n',
    )
  }
  response.writeHead(204).end()
})
const origin = 'http://' + host + ':' + (await listen(source))
const controller = createServer()
const proxy = createServer()
const addr = host + ':' + (await listen(controller))
const port = await listen(proxy)
const [defaults, enabled] = JSON.parse(
  process.argv[2].replaceAll('http://fixture.invalid', origin),
)
const payload = (config) =>
  JSON.stringify({
    ...config,
    secret,
    'external-controller': addr,
    'mixed-port': port,
    tun: { enable: false },
    dns: { enable: false },
    'allow-lan': false,
  })
const dir = await mkdtemp(join(tmpdir(), 'cv-checks-'))
await writeFile(join(dir, 'config.yaml'), payload(defaults))
controller.close()
proxy.close()
const core = spawn(process.env.MIHOMO_STABLE, ['-d', dir], {
  stdio: 'inherit',
  windowsHide: true,
})
let commands = 0
async function control(path, body) {
  commands++
  const response = await fetch('http://' + addr + path, {
    headers: { Authorization: 'Bearer ' + secret },
    method: body ? 'PUT' : 'GET',
    body: body && JSON.stringify(body),
    signal: AbortSignal.timeout(5000),
  })
  assert.ok(
    response.ok,
    path + ' ' + response.status + ' ' + (await response.text()),
  )
}
const reload = (config) =>
  control('/configs?force=true', { payload: payload(config) })
const report = (label) => console.log(label, { commands, ...counts })
const downloads = () => [counts['/proxies'], counts['/rules']]
const probes = () =>
  ['/direct', '/health', '/first', '/second'].map((url) => counts[url] ?? 0)

async function useNode() {
  const [response] = await once(
    get({
      host,
      port,
      path: origin + '/use',
      headers: { Host: new URL(origin).host },
      signal: AbortSignal.timeout(5000),
    }),
    'response',
  )
  assert.equal(response.statusCode, 204)
  response.resume()
}
try {
  for (let i = 0; i < 100 && !counts['/rules']; ++i) {
    assert.equal(core.exitCode, null, 'Mihomo exited during startup')
    await wait(100)
  }
  await wait(2400)
  await control('/version')
  report('startup & idle')
  assert.deepEqual(downloads(), [1, 1])
  assert.deepEqual(probes(), [0, 0, 0, 0])

  for (const file of ['proxies.yaml', 'rules.yaml'])
    await utimes(join(dir, file), 1, 1)
  await reload(defaults)
  for (let i = 0; i < 3; i++) {
    await useNode()
    await wait(1100)
  }
  report('stale cache & active')
  assert.deepEqual(downloads(), [1, 1])
  assert.deepEqual(probes(), [0, 0, 0, 0])
  assert.equal(counts['/use'], 3)
  for (const path of ['/proxies/DIRECT', '/group/first']) {
    await control(
      path +
        '/delay?timeout=3000&url=' +
        encodeURIComponent(origin + '/manual'),
    )
  }
  assert.equal(counts['/manual'], 2)
  for (const path of ['/providers/proxies/source', '/providers/rules/block'])
    await control(path, {})
  assert.deepEqual(downloads(), [2, 2])
  report('manual')

  await reload(enabled)
  await wait(5600)
  report('explicit checks')
  assert.deepEqual(downloads(), [2, 2])
  for (const count of probes())
    assert.ok(count >= 3 && count <= 7, JSON.stringify(counts))

  for (const file of ['proxies.yaml', 'rules.yaml'])
    await writeFile(join(dir, file), '[')
  await reload(defaults)
  await wait(1100)
  // Allow checks already started by the previous configuration to finish.
  const settled = probes()
  report('invalid caches')
  assert.deepEqual(downloads(), [3, 3])

  await rm(join(dir, 'rules.yaml'))
  const embedded = structuredClone(defaults)
  embedded['rule-providers'].block['path-in-bundle'] = 'example.yaml'
  await writeFile(join(dir, 'example.yaml'), 'payload:\n  - example.org\n')
  execFileSync('7z', ['a', 'BundleMRS.7z', 'example.yaml'], {
    cwd: dir,
    windowsHide: true,
  })
  await reload(embedded)
  await wait(1200)
  report('bundled rule file')
  assert.deepEqual(downloads(), [3, 3])
  for (const file of ['proxies.yaml', 'rules.yaml']) await rm(join(dir, file))
  offline = true
  await reload(defaults)
  await wait(3300)
  report('failed first fetch')
  assert.deepEqual(downloads(), [4, 4])
  assert.deepEqual(probes(), settled)
} finally {
  if (core.exitCode === null) {
    core.kill()
    await once(core, 'exit')
  }
  source.close()
  await rm(dir, { recursive: true, force: true })
}
