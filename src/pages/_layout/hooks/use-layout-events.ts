import { invoke } from '@tauri-apps/api/core'
import { useEffect } from 'react'

import { runStateQueryKey } from '@/hooks/use-system-state'
import type { RunState } from '@/services/cmds'
import { subscribeVergeEvents } from '@/services/events'
import { showNotice } from '@/services/notice-service'
import { revalidateQueries, setCacheDataAsync } from '@/services/query-client'

export const useLayoutEvents = (
  handleNotice: (payload: [string, string]) => void,
) => {
  useEffect(() => {
    const revalidateKeys = (keys: readonly string[]) => {
      void revalidateQueries(keys.map((key) => [key]))
    }

    const checkDnsOverride = async () => {
      if (await invoke<boolean>('take_dns_override_notice')) {
        showNotice.info('settings.sections.clash.dnsOverrideDisabled')
        revalidateKeys(['getDnsOverride'])
      }
    }

    return subscribeVergeEvents(
      {
        'verge://refresh-clash-config': () => {
          revalidateKeys([
            'getVersion',
            'getClashConfig',
            'getDnsOverride',
            'getClashInfo',
            'getClashMode',
            'getRuntimeConfig',
            'getRules',
            'getRuleProviders',
          ])
        },
        'verge://refresh-verge-config': () => {
          revalidateKeys([
            'getVergeConfig',
            'getSystemProxy',
            'getAutotemProxy',
          ])
        },
        // Transitions carry the full run-state snapshot, so write it directly to cache.
        'verge://run-state-changed': (payload) => {
          void setCacheDataAsync<RunState>(runStateQueryKey, payload)
        },
        'profile-changed': () => revalidateKeys(['getDnsOverride']),
        'verge://notice-message': (payload) => {
          if (payload[0] === 'dns_override::disabled') {
            void checkDnsOverride().catch(showNotice.error)
          } else {
            handleNotice(payload)
          }
        },
      },
      // Re-read event-only state after subscribing to close the initial race window.
      () => {
        revalidateKeys(['getRuntimeState'])
        void checkDnsOverride().catch(showNotice.error)
      },
    )
  }, [handleNotice])
}
