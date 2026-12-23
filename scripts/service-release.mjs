import { createHash } from 'node:crypto'

const SERVICE_URL_PREFIX =
  'https://github.com/clash-verge-rev/clash-verge-service-ipc/releases/download'

const SERVICE_DIGESTS = {
  'aarch64-apple-darwin':
    'eb8384ab45f98b6e55af731ad6c459416aabdf6e2f8d1331ea4948d70447f67f',
  'aarch64-pc-windows-msvc':
    '02344334085660f3f955a7e28974e59e985ff466d9f96e06d8716b58d73cd930',
  'aarch64-unknown-linux-gnu':
    'c1cfdd523008110638141f38177a918adb0016f1e6e4ae446255ed4bff1f7b0c',
  'armv7-unknown-linux-gnueabihf':
    '41f0357f76c35b65dc70395c41e63fc8804123143a5342a57d9fb7bbae6a1831',
  'i686-pc-windows-msvc':
    'ebce1d7393100509c46464ec751e3b9e785411c560fef2faad3cd0ed2bccac41',
  'i686-unknown-linux-gnu':
    '447f66426c10ade23e68bf23c04d38cdd526284fb7cc8c29e1e7bd479bcfcd2e',
  'x86_64-apple-darwin':
    '3e972e4f5fdc85643e7ea4ffa33a90bcfec0e8cb4747637233a459cecd91f671',
  'x86_64-pc-windows-msvc':
    'eb245d8d88061d3e546918904b4c93eca9c6c8e6cfb5e71b7b0c282d6ee09d59',
  'x86_64-unknown-linux-gnu':
    '4a1868c58c4bd88e9a08e6d6331b789518ef4e33ce947421fdbb02b88a0db160',
}

export function resolveServiceRelease(cargoManifest, host, platform) {
  const dependency = cargoManifest
    .split(/\r?\n/)
    .find((line) => line.trimStart().startsWith('clash_verge_service_ipc ='))
  const packageVersion = dependency?.match(/\bversion\s*=\s*"([^"]+)"/)?.[1]
  if (!packageVersion) {
    throw new Error(
      'clash_verge_service_ipc dependency must declare an inline version',
    )
  }

  const version = `v${packageVersion}`
  if (version !== 'v2.8.2' || !Object.hasOwn(SERVICE_DIGESTS, host)) {
    throw new Error(`No pinned service digest for ${version} ${host}`)
  }
  const archiveExt = platform === 'win32' ? 'zip' : 'tar.gz'
  const archiveFile = `clash-verge-service-ipc-${version}-${host}.${archiveExt}`
  return {
    version,
    archiveFile,
    digest: `sha256:${SERVICE_DIGESTS[host]}`,
    downloadURL: `${SERVICE_URL_PREFIX}/${version}/${archiveFile}`,
  }
}

export function resolveStableRelease(release, name, ext) {
  const version = release.tag_name
  if (
    release.draft !== false ||
    release.prerelease !== false ||
    !/^v\d+\.\d+\.\d+$/.test(version)
  ) {
    throw new Error('Expected an official Mihomo Stable release')
  }
  const zipFile = `${name}-${version}.${ext}`
  const asset = release.assets.find((entry) => entry.name === zipFile)
  if (!/^sha256:[0-9a-f]{64}$/.test(asset?.digest)) {
    throw new Error(`No verified release asset for ${zipFile}`)
  }
  return {
    zipFile,
    digest: asset.digest,
    downloadURL: `https://github.com/MetaCubeX/mihomo/releases/download/${version}/${zipFile}`,
  }
}

export function verifyArchive(bytes, digest) {
  const actual = createHash('sha256').update(bytes).digest('hex')
  if (`sha256:${actual}` !== digest)
    throw new Error('Release archive digest mismatch')
}
