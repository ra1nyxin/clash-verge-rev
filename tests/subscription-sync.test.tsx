// @vitest-environment jsdom
import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, test, vi } from 'vitest'

import { SubscriptionSyncSetting } from '@/components/setting/mods/subscription-sync'
import { initializeLanguage } from '@/services/i18n'

const click = (label: string) => {
  const button = Array.from(document.querySelectorAll('button')).find(
    (b) => b.textContent === label,
  )
  expect(button).toBeDefined()
  button?.click()
}

async function withSetting(
  state: 'unbound' | 'synced' | 'conflict',
  check: (actions: string[], host: HTMLElement) => Promise<void>,
) {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  await initializeLanguage('en')
  const actions: string[] = []
  mockIPC(
    (cmd, args) => {
      if (cmd !== 'subscription_sync') return
      const { action } = args as { action: { kind: string } }
      actions.push(action.kind)
      if (action.kind === 'bind') {
        expect(action).toMatchObject({
          token: 'test-token',
          password: 'sync-password',
        })
        return { state: 'conflict', bound: true, choices: [] }
      }
      return { state, bound: state !== 'unbound', choices: [] }
    },
    { shouldMockEvents: true },
  )
  const host = document.createElement('div')
  document.body.append(host)
  const root = createRoot(host)
  try {
    await act(async () => root.render(<SubscriptionSyncSetting />))
    await act(async () =>
      host.querySelector<HTMLElement>('[role=button]')?.click(),
    )
    await check(actions, host)
  } finally {
    await act(async () => root.unmount())
    host.remove()
    clearMocks()
    vi.unstubAllGlobals()
  }
}

test('binding from Settings masks both credentials and allows deferring a conflict without choosing a winner', () =>
  withSetting('unbound', async (actions, host) => {
    const fields = document.querySelectorAll('input[type=password]')
    expect(fields).toHaveLength(2)
    await act(async () => {
      fields.forEach((field, index) => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          'value',
        )?.set?.call(field, index ? 'sync-password' : 'test-token')
        field.dispatchEvent(new Event('input', { bubbles: true }))
      })
    })
    await act(async () => click('Connect'))
    expect(document.body.textContent).toContain('Keep local, overwrite cloud')
    expect(document.body.textContent).toContain('Keep cloud, overwrite local')
    await act(async () => click('Decide later'))
    expect(actions.filter((action) => action !== 'status')).toEqual(['bind'])
    expect(host.textContent).toContain('Conflict')
  }))

test('disconnect requires confirmation and cancel keeps subscription sync open', () =>
  withSetting('synced', async (actions) => {
    await act(async () => click('Disconnect'))
    expect(document.querySelectorAll('[role=dialog]')).toHaveLength(2)
    await act(async () => click('Cancel'))
    expect(actions).toEqual(['status'])
    await act(async () => click('Disconnect'))
    await act(async () => click('Confirm disconnect'))
    expect(actions).toEqual(['status', 'unbind'])
  }))

test.each([
  ['Keep local, overwrite cloud', 'push', 'Overwrite cloud profiles'],
  ['Keep cloud, overwrite local', 'pull', 'Overwrite local profiles'],
])('conflict choice %s requires confirmation', (choice, kind, title) =>
  withSetting('conflict', async (actions) => {
    await act(async () => click(choice))
    expect(actions).toEqual(['status'])
    expect(document.body.textContent).toContain(title)
    await act(async () => click('Confirm overwrite'))
    expect(actions).toEqual(['status', kind])
  }),
)

test('Escape and background changes dismiss only the overwrite confirmation', () =>
  withSetting('conflict', async (actions) => {
    await act(async () => click('Keep local, overwrite cloud'))
    await act(async () => {
      document
        .querySelectorAll('[role=dialog]')[1]
        .dispatchEvent(
          new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }),
        )
    })
    expect(document.querySelectorAll('[role=dialog]')).toHaveLength(1)
    await act(async () => click('Keep cloud, overwrite local'))
    await act(async () =>
      emit('subscription-sync', { state: 'synced', bound: true, choices: [] }),
    )
    expect(document.querySelectorAll('[role=dialog]')).toHaveLength(1)
    expect(actions).toEqual(['status'])
  }))
test('sync now sends one immediate request and verification opens the form directly', () =>
  withSetting('synced', async (actions) => {
    await act(async () => {
      click('Sync now')
      click('Sync now')
    })
    expect(actions).toEqual(['status', 'sync'])
    await act(async () => click('Verify again'))
    expect(document.querySelectorAll('input[type=password]')).toHaveLength(2)
    expect(document.body.textContent).toContain('Get token ↗')
    expect(actions).toEqual(['status', 'sync'])
  }))
