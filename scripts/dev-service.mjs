import { execFileSync, spawn } from 'node:child_process'
import { access } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const developmentServiceDirectoryEnvironment =
  'CLASH_VERGE_DEV_SERVICE_DIR'
const scriptDirectory = dirname(fileURLToPath(import.meta.url))
const repositoryRoot = resolve(scriptDirectory, '..')
const serviceRepository = resolve(
  repositoryRoot,
  '..',
  'clash-verge-service-ipc',
)
const serviceManifest = join(serviceRepository, 'Cargo.toml')
function executable(name, platform) {
  return join(
    serviceRepository,
    'target',
    'debug',
    platform === 'win32' ? `${name}.exe` : name,
  )
}

function run(command, args, options = {}) {
  return new Promise((resolvePromise, reject) => {
    const child = spawn(command, args, {
      env: options.env ?? process.env,
      stdio: options.stdio ?? 'inherit',
      windowsHide: true,
    })
    child.once('error', reject)
    child.once('exit', (code, signal) => {
      if (code === 0) {
        resolvePromise()
        return
      }
      const error = new Error(
        `${command} failed with ${signal ? `signal ${signal}` : `exit code ${code}`}`,
      )
      error.exitCode = code
      reject(error)
    })
  })
}

export async function prepareDevelopmentService({
  platform = process.platform,
} = {}) {
  await access(serviceManifest)
  await run('cargo', [
    'build',
    '--manifest-path',
    serviceManifest,
    '--features',
    'standalone,client',
    '--bins',
  ])

  const service = executable('clash-verge-service', platform)
  await access(service)
  return dirname(service)
}

export async function ensureDevelopmentService({
  platform = process.platform,
} = {}) {
  const directory = await prepareDevelopmentService({ platform })
  const suffix = platform === 'win32' ? '.exe' : ''
  const core = `verge-mihomo${suffix}`
  const host = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(
    /^host: (\S+)/m,
  )?.[1]
  if (!host) throw new Error('Cannot determine the local Rust host')
  const path = join(
    repositoryRoot,
    'src-tauri',
    'sidecar',
    `verge-mihomo-${host}${suffix}`,
  )
  await access(path)
  console.warn(
    'Service mode uses the system Clash Verge service and may request authorization to replace it.',
  )
  await run(join(directory, `clash-verge-service-install${suffix}`), [
    '--prepare-install',
    '--ensure',
    '--core',
    core,
    path,
  ])
  return directory
}
