// @vitest-environment jsdom
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, test, vi } from 'vitest'

import { useRenderList } from '@/components/proxy/use-render-list'
import { ProxiesContext, RefreshersContext } from '@/providers/app-data-context'
import type { ProxyViewV1 } from '@/types/proxy-view'

const capabilities = {
  alive: true,
  udp: true,
  xudp: false,
  tfo: false,
  mptcp: false,
  smux: false,
  history: [],
}

const view: ProxyViewV1 = {
  schemaVersion: 1,
  orderSource: 'runtime',
  providerState: 'ready',
  global: null,
  direct: null,
  standalone: [],
  providers: [],
  groups: [
    {
      ...capabilities,
      name: 'Group',
      type: 'Selector',
      members: [{ kind: 'node', name: 'example', recordId: 'c:0' }],
    },
  ],
  records: {
    'c:0': {
      ...capabilities,
      recordId: 'c:0',
      name: 'example',
      type: 'Shadowsocks',
      source: { kind: 'core', proxyName: 'example' },
    },
  },
}

function Chain() {
  const { renderList } = useRenderList('rule', true, 'Group')
  return <div>{renderList.map((item) => item.member?.member.ref.name)}</div>
}

test('opening the chain list displays nodes without requesting latency checks', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  vi.useFakeTimers()
  const requests: string[] = []
  mockIPC((command) => {
    requests.push(command)
    return {}
  })
  const container = document.createElement('div')
  const root = createRoot(container)
  const refresh = async () => {}
  try {
    await act(async () =>
      root.render(
        <RefreshersContext
          value={{
            refreshProxy: refresh,
            refreshRules: refresh,
            refreshClashConfig: refresh,
            refreshSysproxy: refresh,
            refreshRuleProviders: refresh,
            refreshAll: refresh,
          }}
        >
          <ProxiesContext
            value={{
              proxyView: view,
              isProxyViewPending: false,
              isProxyViewError: false,
              subscribe: () => () => {},
            }}
          >
            <Chain />
          </ProxiesContext>
        </RefreshersContext>,
      ),
    )
    await act(async () => vi.advanceTimersByTimeAsync(1000))
    expect(container.textContent).toContain('example')
    expect(
      requests.filter((command) => /delay|healthcheck/.test(command)),
    ).toEqual([])
  } finally {
    await act(async () => root.unmount())
    clearMocks()
    vi.useRealTimers()
    vi.unstubAllGlobals()
  }
})
