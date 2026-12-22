import { invoke } from '@tauri-apps/api/core'
import { expect, it, vi } from 'vitest'

import {
  runtimeStatus,
  probeTargets,
  summarize,
  previewPrivacy,
  applyPrivacy,
} from './dns-privacy'

const special = {
  uid: 'a',
  name: 'Office',
  current: true,
  enabled: true,
  special: true,
  pinned: false,
  pending: false,
  before: {},
  after: {},
  original: {},
}
it('keeps special profiles by default and lets pinned profiles adopt unchanged shared DNS', () => {
  const pinned = { ...special, uid: 'b', pinned: true }
  expect(summarize([special, pinned], true, new Map())).toMatchObject({
    blocked: null,
    choices: [],
    changed: false,
  })
  expect(summarize([pinned], false, new Map([['b', true]]))).toMatchObject({
    changed: true,
    choices: [{ uid: 'b', enabled: true }],
  })
})
it('includes ordinary profiles and explicitly enabled special profiles, without re-enabling opted out profiles', () => {
  const profiles = [
    special,
    { ...special, uid: 'b', enabled: false },
    { ...special, uid: 'c', enabled: false, special: false },
  ]
  expect(
    summarize(
      profiles,
      true,
      new Map([
        ['a', false],
        ['b', true],
      ]),
    ),
  ).toMatchObject({
    blocked: null,
    enabled: 2,
    changed: true,
    choices: [
      { uid: 'a', enabled: false },
      { uid: 'b', enabled: true },
    ],
  })
})
it('blocks unreadable active profiles but skips unreadable inactive profiles without assuming consent', () => {
  expect(
    summarize([{ ...special, pending: true }], true, new Map()).blocked,
  ).toBe('pending')
  expect(
    summarize(
      [{ ...special, pending: true, current: false, enabled: false }],
      true,
      new Map(),
    ),
  ).toMatchObject({ blocked: null, enabled: 0, changed: false })
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
it('checks only local settings with multiple presets and propagates stale preview failures without retry', async () => {
  const options = {
    presets: ['alibaba', 'google'] as ('alibaba' | 'google')[],
    strengthenTun: false,
    restoreCertificate: false,
  }
  vi.mocked(invoke)
    .mockResolvedValueOnce({ token: 't' })
    .mockRejectedValueOnce('stale')
  const preview = await previewPrivacy(options)
  expect(invoke).toHaveBeenCalledExactlyOnceWith('get_dns_privacy_preview', {
    options,
  })
  await expect(applyPrivacy(options, preview.token, [])).rejects.toBe('stale')
  expect(invoke).toHaveBeenCalledTimes(2)
  expect(invoke).toHaveBeenLastCalledWith('apply_dns_privacy', {
    token: 't',
    options,
    choices: [],
  })
})
it('limits manual probes to configured presets and avoids bypassing custom routing', () => {
  expect(
    probeTargets({
      dns: {
        nameserver: [
          'https://custom.test/dns-query',
          'https://dns.google/dns-query',
        ],
      },
    }),
  ).toEqual(['https://dns.google/dns-query'])
  expect(
    probeTargets({
      dns: {
        nameserver: ['https://dns.google/dns-query'],
        'respect-rules': true,
      },
    }),
  ).toEqual([])
})
it('never confirms security for an unverified runtime or a partially unknown resolver path', () => {
  expect(runtimeStatus(false, [{ status: 'risk' }])).toBe('risk')
  expect(runtimeStatus(false, [{ status: 'safe' }])).toBe('unknown')
  expect(runtimeStatus(true, [{ status: 'safe' }, { status: 'unknown' }])).toBe(
    'unknown',
  )
  expect(runtimeStatus(true, [{ status: 'unknown' }, { status: 'risk' }])).toBe(
    'risk',
  )
  expect(runtimeStatus(true, [{ status: 'safe' }, { status: 'na' }])).toBe(
    'safe',
  )
  expect(runtimeStatus(true, [{ status: 'safe' }, { status: 'notice' }])).toBe(
    'notice',
  )
  expect(runtimeStatus(true, [])).toBe('unknown')
})
