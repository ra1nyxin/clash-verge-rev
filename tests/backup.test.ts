import { createInstance } from 'i18next'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { I18nextProvider } from 'react-i18next'
import { expect, test } from 'vitest'

import { BackupScopeLabel } from '@/components/setting/mods/backup-scope-label'
import settings from '@/locales/zh/settings.json'

test('restoring a full backup on a bound device shows both scopes', async () => {
  const i18n = createInstance()
  await i18n.init({
    lng: 'zh',
    resources: { zh: { translation: { settings } } },
  })
  const label = renderToStaticMarkup(
    createElement(
      I18nextProvider,
      { i18n },
      createElement(BackupScopeLabel, {
        scope: { includesProfiles: true, restoresProfiles: false },
      }),
    ),
  )
  expect(label).toContain('归档包含应用设置和订阅')
  expect(label).toContain('仅恢复应用设置，保留本机订阅')
})
