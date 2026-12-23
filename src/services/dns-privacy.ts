import { invoke } from '@tauri-apps/api/core'
export const providers = {
  alibaba: 'https://dns.alidns.com/dns-query',
  tencent: 'https://doh.pub/dns-query',
  google: 'https://dns.google/dns-query',
  cloudflare: 'https://cloudflare-dns.com/dns-query',
}
export type Provider = keyof typeof providers
export interface Options {
  presets: Provider[]
  strengthenTun: boolean
  restoreCertificate: boolean
}
export interface Field {
  path: string
  before: unknown
  after: unknown
  status: 'safe' | 'risk' | 'unknown' | 'notice' | 'na'
  reasons: string[]
}
interface Plan {
  fields: Field[]
  shared: Record<string, unknown>
  tun: Record<string, unknown>
}
export interface Preview {
  token: string
  profiles: Profile[]
  sharedChanged: boolean
  plan: Plan
  runtime: Plan | null
  verified: boolean
}
export const previewPrivacy = (options: Options) =>
  invoke<Preview>('get_dns_privacy_preview', { options })
export const applyPrivacy = (
  options: Options,
  token: string,
  choices: ReturnType<typeof summarize>['choices'],
) =>
  invoke<{
    saved: string[]
    verified: boolean
    runtime: Plan | null
    listener_unverified: boolean
  }>('apply_dns_privacy', {
    options,
    token,
    choices,
  })
export interface Profile {
  uid: string
  name: string
  current: boolean
  enabled: boolean
  pinned: boolean
  special: boolean
  pending: boolean
  before: Record<string, unknown>
  after: Record<string, unknown>
  original: Record<string, unknown>
}

export function summarize(
  profiles: Profile[],
  sharedChanged: boolean,
  decisions: Map<string, boolean>,
) {
  const choices: { uid: string; enabled: boolean }[] = []
  let enabled = 0
  let changed = false
  for (const p of profiles) {
    if (p.pending) continue
    const next = p.special ? (decisions.get(p.uid) ?? p.enabled) : true
    if (p.special && decisions.has(p.uid))
      choices.push({ uid: p.uid, enabled: next })
    if (next) enabled++
    if (next !== p.enabled || (p.pinned && decisions.get(p.uid))) changed = true
  }
  const blocked = profiles.some(
    (p) => p.pending && (p.current || (sharedChanged && p.enabled)),
  )
  return {
    blocked: blocked ? ('pending' as const) : null,
    enabled,
    changed,
    choices,
  }
}

export function probeTargets(shared: Record<string, unknown>) {
  const dns = shared.dns as Record<string, unknown> | undefined
  const servers = dns?.nameserver
  if (
    dns?.['respect-rules'] ||
    !Array.isArray(servers) ||
    servers.some((s) => typeof s !== 'string' || s.includes('#'))
  )
    return []
  return Object.values(providers).filter((endpoint) =>
    servers.includes(endpoint),
  )
}
export const probePrivacy = (endpoint: string) =>
  invoke<
    'ok' | 'timeout' | 'certificate' | 'invalid' | 'network' | 'unsupported'
  >('probe_dns_privacy', { endpoint })

export function runtimeStatus(
  verified: boolean,
  fields: Pick<Field, 'status'>[],
): Field['status'] {
  const status = configurationStatus(fields)
  return !verified && status !== 'risk' ? 'unknown' : status
}

export function configurationStatus(
  fields: Pick<Field, 'status'>[],
): Field['status'] {
  if (fields.some((f) => f.status === 'risk')) return 'risk'
  if (!fields.length || fields.some((f) => f.status === 'unknown'))
    return 'unknown'
  if (fields.some((f) => f.status === 'notice')) return 'notice'
  return fields.some((f) => f.status === 'safe') ? 'safe' : 'na'
}
