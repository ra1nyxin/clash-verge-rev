// @vitest-environment jsdom
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, test, vi } from 'vitest'

import { AppUpdateSetting } from '@/components/setting/mods/app-update'
import { checkAppUpdate } from '@/services/cmds'
import { plugins } from '@root/src-tauri/tauri.conf.json'

vi.mock('@root/src-tauri/tauri.conf.json', () => ({ plugins: {} }))
vi.mock('@/services/cmds', () => ({ checkAppUpdate: vi.fn(async () => false) }))
vi.mock('@/services/notice-service', () => ({ showNotice: {} }))
vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}))

test('only a configured AutoBuild channel offers a manual update check', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  const host = document.createElement('div')
  const root = createRoot(host)
  const render = () => act(async () => root.render(<AppUpdateSetting />))
  try {
    await render()
    expect(host.childElementCount).toBe(0)

    const updater = { endpoints: ['https://example.org/latest.json'], pubkey: '' }
    Object.assign(plugins, { autobuild: { repository: 'owner/repo' }, updater })
    await render()
    expect(host.childElementCount).toBe(0)

    updater.pubkey = 'test-public-key'
    await render()
    const button = host.querySelector<HTMLElement>('[role=button]')
    expect(button?.textContent).toContain('checkUpdates')
    expect(checkAppUpdate).not.toHaveBeenCalled()
    await act(async () => button?.click())
    expect(checkAppUpdate).toHaveBeenCalledTimes(1)
  } finally {
    await act(async () => root.unmount())
    vi.unstubAllGlobals()
  }
})
