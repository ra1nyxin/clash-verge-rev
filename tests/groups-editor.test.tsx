// @vitest-environment jsdom
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import i18n from 'i18next'
import { load } from 'js-yaml'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { initReactI18next } from 'react-i18next'
import { expect, test, vi } from 'vitest'

import { GroupsEditorViewer } from '@/components/profile/groups-editor-viewer'
import profiles from '@/locales/en/profiles.json'
import shared from '@/locales/en/shared.json'

await i18n.use(initReactI18next).init({
  lng: 'en',
  resources: { en: { translation: { profiles, shared } } },
})

function click(label: string) {
  const button = Array.from(document.querySelectorAll('button')).find(
    (el) => el.textContent === label,
  )
  expect(button).toBeDefined()
  button?.click()
}

test('adding a group in the visual editor saves no automatic check interval', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
  let saved = ''
  mockIPC((command, args) => {
    if (command === 'read_profile_file') return '{}'
    if (command === 'save_profile_file') {
      saved = (args as { fileData: string }).fileData
      return { status: 'valid' }
    }
    return []
  })
  const root = createRoot(document.createElement('div'))
  try {
    await act(async () =>
      root.render(
        <GroupsEditorViewer
          open
          profileUid="profile"
          property="groups"
          proxiesUid="proxies"
          mergeUid="merge"
          onClose={() => {}}
        />,
      ),
    )
    const input = document.querySelector('input[name="name"]')
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        'value',
      )?.set?.call(input, 'manual')
      input?.dispatchEvent(new Event('input', { bubbles: true }))
    })
    await act(async () => click(profiles.modals.groupsEditor.actions.prepend))
    await act(async () => click(shared.actions.save))
    const { prepend } = load(saved) as { prepend: IProxyGroupConfig[] }
    expect(prepend[0]).toMatchObject({ name: 'manual', type: 'select' })
    expect(prepend[0]).not.toHaveProperty('interval')
  } finally {
    await act(async () => root.unmount())
    clearMocks()
    vi.unstubAllGlobals()
  }
})
