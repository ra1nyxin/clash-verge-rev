import { useTranslation } from 'react-i18next'

export function BackupScopeLabel({ scope }: { scope: IBackupScope }) {
  const { t } = useTranslation()
  const archive = scope.includesProfiles
    ? t('settings.modals.backup.scope.full')
    : t('settings.modals.backup.scope.settings')
  const restore = scope.restoresProfiles
    ? t('settings.modals.backup.scope.restoreFull')
    : t('settings.modals.backup.scope.restoreSettings')
  return [archive, restore].join(' · ')
}
