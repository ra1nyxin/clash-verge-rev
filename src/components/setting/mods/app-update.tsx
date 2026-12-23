import { useTranslation } from 'react-i18next'

import { checkAppUpdate } from '@/services/cmds'
import { showNotice } from '@/services/notice-service'
import { plugins } from '@root/src-tauri/tauri.conf.json'

import { SettingItem } from './setting-comp'

export const AppUpdateSetting = () => {
  const { t } = useTranslation()
  const { autobuild, updater } = plugins as {
    autobuild?: { repository?: string }
    updater?: { pubkey?: string; endpoints?: string[] }
  }
  if (
    !autobuild?.repository?.trim() ||
    !updater?.pubkey?.trim() ||
    !updater.endpoints?.[0]?.trim()
  ) {
    return null
  }

  return (
    <SettingItem
      label={t('settings.components.verge.advanced.fields.checkUpdates')}
      onClick={async () => {
        try {
          if (await checkAppUpdate()) {
            showNotice.info(
              'settings.components.verge.advanced.notifications.latestVersion',
            )
          }
        } catch (error) {
          showNotice.error(error)
        }
      }}
    />
  )
}
