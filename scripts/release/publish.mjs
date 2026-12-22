import { createHash } from 'node:crypto'
import { execFileSync } from 'node:child_process'
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const branch = 'heads/autobuild-updates'

export async function publish(cwd, { GH_TOKEN, ...env }, request = fetch) {
  const { GITHUB_SHA, GITHUB_REPOSITORY } = env
  if (!GH_TOKEN || !/^[0-9a-f]{40}$/.test(GITHUB_SHA))
    throw new Error('Expected a GitHub token and commit SHA')

  const script = fileURLToPath(new URL('./autobuild.mjs', import.meta.url))
  execFileSync(process.execPath, [script, 'manifest'], {
    cwd,
    env,
    stdio: 'inherit',
  })
  const content = readFileSync(join(cwd, 'latest.json'), 'utf8')
  const { version } = JSON.parse(content)
  const tag = `autobuild-${version}`
  const directory = join(cwd, 'release-assets')
  const files = readdirSync(directory)
  // manifest verified all twelve expected files and their signatures.
  if (files.length !== 24) throw new Error('Unexpected release files')

  async function api(path, method = 'GET', data) {
    const upload = Buffer.isBuffer(data)
    const host = upload ? 'uploads' : 'api'
    const url = `https://${host}.github.com/repos/${GITHUB_REPOSITORY}/${path}`
    const response = await request(url, {
      method,
      redirect: 'error',
      headers: {
        Authorization: `Bearer ${GH_TOKEN}`,
        'Content-Type': upload
          ? 'application/octet-stream'
          : 'application/json',
      },
      body: upload ? data : JSON.stringify(data),
    })
    if (
      response.status === 404 &&
      (path === `git/ref/${branch}` || path === `git/ref/tags/${tag}`)
    )
      return null
    if (!response.ok)
      throw new Error(`GitHub ${method} ${path}: ${response.status}`)
    return response.json()
  }

  async function requireDevHead() {
    const head = await api('git/ref/heads/dev')
    if (head.object.sha !== GITHUB_SHA)
      throw new Error('Autobuild commit is obsolete')
  }
  await requireDevHead()

  // Pin the version read and the new commit to the same parent. A competing
  // publisher cannot be overwritten by a late, non-fast-forward ref update.
  const parent = (await api(`git/ref/${branch}`))?.object.sha
  if (parent) {
    const current = await api(`contents/latest.json?ref=${parent}`)
    const previous = JSON.parse(
      Buffer.from(current.content, 'base64').toString(),
    )
    if (
      previous.repository !== GITHUB_REPOSITORY ||
      !/^\d+\.\d+\.\d+$/.test(previous.version) ||
      version.localeCompare(previous.version, 'en', { numeric: true }) <= 0
    )
      throw new Error('Invalid or already published Autobuild version')
  }

  // GitHub ignores target_commitish if the tag already exists.
  if (await api(`git/ref/tags/${tag}`))
    throw new Error('Autobuild tag already exists')
  const { id } = await api('releases', 'POST', {
    tag_name: tag,
    target_commitish: GITHUB_SHA,
    name: `Clash Verge Rev AutoBuild ${version}`,
    body: `构建提交 ${GITHUB_SHA}。未集成更新器的旧版需先手动覆盖安装一次。`,
    draft: true,
    prerelease: true,
  })
  const digests = new Map()
  for (const name of files) {
    const bytes = readFileSync(join(directory, name))
    digests.set(
      name,
      `sha256:${createHash('sha256').update(bytes).digest('hex')}`,
    )
    await api(
      `releases/${id}/assets?name=${encodeURIComponent(name)}`,
      'POST',
      bytes,
    )
  }
  function checkAssets(release, draft) {
    const names = new Set()
    for (const asset of release.assets) {
      const { name, digest, state, browser_download_url } = asset
      const url = `https://github.com/${GITHUB_REPOSITORY}/releases/download/${tag}/${name}`
      if (
        state !== 'uploaded' ||
        !digests.has(name) ||
        digests.get(name) !== digest ||
        (!draft && browser_download_url !== url)
      )
        throw new Error(`Invalid release asset ${name}`)
      names.add(name)
    }
    if (
      release.tag_name !== tag ||
      release.draft !== draft ||
      names.size !== digests.size
    )
      throw new Error('Incomplete release assets')
  }
  checkAssets(await api(`releases/${id}`), true)
  await requireDevHead()
  checkAssets(await api(`releases/${id}`, 'PATCH', { draft: false }), false)

  const tree = await api('git/trees', 'POST', {
    tree: [{ path: 'latest.json', mode: '100644', type: 'blob', content }],
  })
  const { sha } = await api('git/commits', 'POST', {
    message: `Publish ${tag}`,
    tree: tree.sha,
    parents: parent ? [parent] : [],
  })
  await requireDevHead()
  if (parent) await api(`git/refs/${branch}`, 'PATCH', { sha, force: false })
  else await api('git/refs', 'POST', { ref: `refs/${branch}`, sha })
}

if (import.meta.main) await publish(process.cwd(), process.env)
