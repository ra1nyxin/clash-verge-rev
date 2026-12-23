// @vitest-environment jsdom

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks'
import { act, createRef, StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { SWRConfig } from 'swr'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { ClashInfoCard } from '@/components/home/clash-info-card'
import { TunnelsViewer } from '@/components/setting/mods/tunnels-viewer'
import { useProxiesData } from '@/providers/app-data-context'
import { AppDataProvider } from '@/providers/app-data-provider'
import { initializeLanguage } from '@/services/i18n'
import type { ProxyViewV1 } from '@/types/proxy-view'

let root: ReturnType<typeof createRoot>
let host: HTMLElement
let uptime = 65000
let visible = true
let minimized = false
let selection = 'node-0'
let disconnected = false
const requests: string[] = []

const names = Array.from({ length: 2000 }, (_, index) => 'node-' + index)
const capabilities = {
  alive: true,
  history: [],
  udp: true,
  xudp: false,
  tfo: false,
  mptcp: false,
  smux: false,
}

const proxyView = (): ProxyViewV1 => ({
  schemaVersion: 1,
  orderSource: 'runtime',
  providerState: 'ready',
  global: null,
  direct: null,
  records: Object.fromEntries(
    names.map((name) => [
      name,
      {
        ...capabilities,
        name,
        recordId: name,
        type: 'Socks5',
        source: { kind: 'core' as const, proxyName: name },
      },
    ]),
  ),
  standalone: names,
  providers: [],
  groups: [
    {
      ...capabilities,
      name: 'Example',
      type: 'Selector',
      now: selection,
      members: names.map((name) => ({ kind: 'node', name, recordId: name })),
    },
  ],
})

beforeEach(async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  await initializeLanguage('en')
  vi.useFakeTimers()
  uptime = 65000
  visible = true
  minimized = false
  selection = 'node-0'
  disconnected = false
  requests.length = 0
  mockWindows('main')
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'plugin:window|is_minimized':
          return minimized
        case 'plugin:window|is_visible':
          return visible
        case 'get_runtime_config':
          return {
            tunnels: [
              {
                address: '127.0.0.1:8080',
                target: 'localhost:8000',
                network: ['tcp'],
              },
            ],
          }
        case 'get_proxy_view':
          requests.push(cmd)
          if (disconnected) throw new Error('controller offline')
          return proxyView()
        case 'get_app_uptime':
          requests.push(cmd)
          return uptime
        default:
          return {}
      }
    },
    { shouldMockEvents: true },
  )
  host = document.createElement('div')
  document.body.append(host)
  root = createRoot(host)
})

afterEach(async () => {
  await act(async () => root.unmount())
  host.remove()
  clearMocks()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

const cache = () => new Map()
const render = async (children: React.ReactNode) =>
  act(async () => {
    root.render(
      <StrictMode>
        <SWRConfig value={{ provider: cache }}>
          <AppDataProvider>{children}</AppDataProvider>
        </SWRConfig>
      </StrictMode>,
    )
  })

const advance = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms)
  })

it('leaves the settings page idle for ten minutes with the tunnel dialog closed', async () => {
  const dialog = createRef<{ open: () => void; close: () => void }>()
  await render(<TunnelsViewer ref={dialog} />)
  requests.length = 0
  await advance(600_000)
  expect({
    proxyView: requests.filter((cmd) => cmd === 'get_proxy_view').length,
    uptime: requests.filter((cmd) => cmd === 'get_app_uptime').length,
  }).toEqual({ proxyView: 0, uptime: 0 })
})

const switchWindow = async (show: boolean) => {
  visible = show
  await act(async () => {
    document.dispatchEvent(new Event('focus'))
  })
  await advance(60)
}

it('refreshes the open tunnel dialog, suspends in the tray and resumes immediately', async () => {
  const dialog = createRef<{ open: () => void; close: () => void }>()
  await render(<TunnelsViewer ref={dialog} />)
  await act(async () => dialog.current?.open())
  await advance(15_000)
  expect(requests).toEqual(['get_proxy_view', 'get_proxy_view'])
  requests.length = 0
  await switchWindow(false)
  await advance(60_000)
  expect(requests).toEqual([])
  await switchWindow(true)
  expect(requests).toEqual(['get_proxy_view'])
  await act(async () => dialog.current?.close())
  requests.length = 0
  await advance(60_000)
  expect(requests).toEqual([])
})

function SelectedNode() {
  const { proxyView } = useProxiesData()
  return <span>{proxyView?.groups[0]?.now}</span>
}

it('shares live selections, reacts to controller changes and merges tray and config events', async () => {
  await render(
    <>
      <SelectedNode />
      <SelectedNode />
    </>,
  )
  expect(host.textContent).toBe('node-0node-0')
  expect(requests).toEqual(['get_proxy_view'])

  selection = 'node-1'
  await advance(15000)
  expect(host.textContent).toBe('node-1node-1')
  requests.length = 0

  selection = 'node-2'
  await act(async () => {
    await emit('verge://refresh-proxy-config')
    await emit('verge://refresh-clash-config')
  })
  await advance(200)
  expect(host.textContent).toBe('node-2node-2')
  expect(requests).toEqual(['get_proxy_view'])

  selection = 'node-3'
  await act(async () => {
    await emit('verge://refresh-clash-config')
  })
  await advance(200)
  expect(host.textContent).toBe('node-3node-3')

  selection = 'node-4'
  await act(async () => {
    await emit('verge://refresh-proxy-config')
  })
  await advance(200)
  expect(host.textContent).toBe('node-4node-4')
})

it('waits for the native window and rechecks after navigation even with a warm cache', async () => {
  visible = false
  await render(<SelectedNode key="home" />)
  expect(requests).toEqual([])
  await switchWindow(true)
  expect(host.textContent).toBe('node-0')
  selection = 'node-1'
  await render(<SelectedNode key="proxies" />)
  await advance(100)
  expect(host.textContent).toBe('node-1')
  await switchWindow(false)
  selection = 'node-2'
  await switchWindow(true)
  expect(host.textContent).toBe('node-2')
  expect(requests).toHaveLength(3)
})

it('times the visible home info card locally and recalibrates on return and wake', async () => {
  let intersect: (visible: boolean) => void
  vi.stubGlobal(
    'IntersectionObserver',
    class {
      constructor(
        callback: (entries: Partial<IntersectionObserverEntry>[]) => void,
      ) {
        intersect = (show) =>
          callback([{ isIntersecting: show, intersectionRatio: show ? 1 : 0 }])
      }
      observe() {}
      disconnect() {}
    },
  )
  await render(<ClashInfoCard />)
  expect(requests).toEqual([])
  await act(async () => intersect(true))
  expect(host.textContent).toContain('0:01:05')
  await advance(61000)
  expect(host.textContent).toContain('0:02:06')
  expect(requests).toEqual(['get_app_uptime'])

  await act(async () => intersect(false))
  await advance(15000)
  await switchWindow(false)
  await act(async () => intersect(true))
  expect(requests).toHaveLength(1)
  uptime = 150000
  await switchWindow(true)
  expect(host.textContent).toContain('0:02:30')
  expect(requests).toHaveLength(2)

  uptime = 3600000
  vi.setSystemTime(Date.now() + 3600000)
  await advance(1000)
  expect(host.textContent).toContain('1:00:00')
  expect(requests).toHaveLength(3)
})

it('stops pending controller retries while hidden and recovers on return', async () => {
  disconnected = true
  await render(<SelectedNode />)
  expect(requests).toEqual(['get_proxy_view'])
  await switchWindow(false)
  await advance(60_000)
  expect(requests).toEqual(['get_proxy_view'])
  disconnected = false
  await switchWindow(true)
  expect(host.textContent).toBe('node-0')
})

it('ignores a minimized native window even if its document remains visible', async () => {
  minimized = true
  await render(<SelectedNode />)
  await advance(30_000)
  expect(requests).toEqual([])
  minimized = false
  await switchWindow(true)
  expect(host.textContent).toBe('node-0')
})

it('uses the scheduled poll if a tray switch lands just before it', async () => {
  await render(<SelectedNode />)
  await advance(14_990)
  selection = 'node-1'
  await act(async () => {
    await emit('verge://refresh-proxy-config')
  })
  await advance(200)
  expect(host.textContent).toBe('node-1')
  expect(requests).toEqual(['get_proxy_view', 'get_proxy_view'])
})
