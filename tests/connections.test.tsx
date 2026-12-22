// @vitest-environment jsdom
import dayjs from 'dayjs'
import relativeTime from 'dayjs/plugin/relativeTime'
import i18n from 'i18next'
import { load } from 'js-yaml'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { initReactI18next } from 'react-i18next'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import connections from '@/locales/en/connections.json'
import proxies from '@/locales/en/proxies.json'
import rules from '@/locales/en/rules.json'
import shared from '@/locales/en/shared.json'
import zhConnections from '@/locales/zh/connections.json'
import ConnectionsPage from '@/pages/connections'
import {
  ClashConfigContext,
  ProxiesContext,
} from '@/providers/app-data-context'

// Only load the icons used here. Importing the entire barrel in Node loads 10k files.
vi.mock('@mui/icons-material', async () => ({
  DeleteForeverRounded: (
    await import('@mui/icons-material/DeleteForeverRounded')
  ).default,
  TableChartRounded: (await import('@mui/icons-material/TableChartRounded'))
    .default,
  TableRowsRounded: (await import('@mui/icons-material/TableRowsRounded'))
    .default,
  ViewColumnRounded: (await import('@mui/icons-material/ViewColumnRounded'))
    .default,
  ClearRounded: (await import('@mui/icons-material/ClearRounded')).default,
  CloseRounded: (await import('@mui/icons-material/CloseRounded')).default,
  DragIndicatorRounded: (
    await import('@mui/icons-material/DragIndicatorRounded')
  ).default,
  InboxRounded: (await import('@mui/icons-material/InboxRounded')).default,
  InfoRounded: (await import('@mui/icons-material/InfoRounded')).default,
  CodeRounded: (await import('@mui/icons-material/CodeRounded')).default,
  ViewModuleRounded: (await import('@mui/icons-material/ViewModuleRounded'))
    .default,
}))

const { files, profiles, groupNames } = vi.hoisted(() => ({
  groupNames: ['Work proxy'],
  files: new Map<string, string>(),
  profiles: {
    current: 'a',
    items: [
      { uid: 'a', type: 'remote', name: 'Work', option: { rules: 'a-rules' } },
      { uid: 'b', type: 'remote', name: 'Home', option: { rules: 'b-rules' } },
      { uid: 'a-rules', type: 'rules', file: 'a-rules.yaml' },
      { uid: 'b-rules', type: 'rules' },
    ],
  },
}))

vi.mock('@tauri-apps/api/core', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@tauri-apps/api/core')>()),
  invoke: async (
    command: string,
    args: { index: string; fileData: string },
  ) => {
    switch (command) {
      case 'get_proxy_view':
        return {
          schemaVersion: 1,
          groups: groupNames.map((name) => ({ name })),
          global: null,
        }
      case 'get_profiles':
        return structuredClone(profiles)
      case 'read_profile_file':
        return files.get(args.index)
      case 'save_profile_file':
        files.set(args.index, args.fileData)
        return { status: 'valid' }
      default:
        throw new Error(command)
    }
  },
}))

const { socket, closeAll } = vi.hoisted(() => {
  let receive: (message: { type: string; data: string }) => void
  const socket = {
    addListener: (listener: typeof receive) => {
      receive = listener
    },
    close: async () => {},
    send: (connections: unknown[]) =>
      receive({ type: 'Text', data: JSON.stringify({ connections }) }),
  }
  return { socket, closeAll: vi.fn(async () => socket.send([])) }
})

vi.mock('tauri-plugin-mihomo-api', () => ({
  MihomoWebSocket: { connect_connections: async () => socket },
  closeAllConnections: closeAll,
  closeConnection: vi.fn(),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    isVisible: async () => true,
    onFocusChanged: async () => () => {},
    listen: async () => () => {},
  }),
}))

dayjs.extend(relativeTime)
await i18n.use(initReactI18next).init({
  lng: 'en',
  resources: { en: { translation: { connections, shared, proxies, rules } } },
})

const page = (
  <ProxiesContext
    value={{
      proxyView: {
        schemaVersion: 1,
        orderSource: 'runtime',
        global: null,
        direct: 'DIRECT',
        providerState: 'ready',
        standalone: [],
        records: {},
        providers: [],
        groups: [
          {
            name: 'Work proxy',
            type: 'Selector',
            alive: true,
            history: [],
            members: [],
            udp: true,
            xudp: false,
            tfo: false,
            mptcp: false,
            smux: false,
          },
        ],
      },
      isProxyViewError: false,
      isProxyViewPending: false,
      subscribe: () => () => {},
    }}
  >
    <ClashConfigContext
      value={{ clashConfig: undefined, isClashConfigPending: false }}
    >
      <ConnectionsPage />
    </ClashConfigContext>
  </ProxiesContext>
)

const host = document.createElement('div')
document.body.append(host)
let snapshotTime = Date.now()
let root: ReturnType<typeof createRoot>

beforeEach(async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  // Start each case with a fresh snapshot beyond the socket throttle window.
  snapshotTime += 2000
  await i18n.changeLanguage('en')
  vi.spyOn(Date, 'now').mockReturnValue(snapshotTime)
  // jsdom provides no layout measurements for virtualized rows.
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(480)
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(
    new DOMRect(0, 0, 640, 480),
  )
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  )
  profiles.current = 'a'
  profiles.items[0].option!.rules = 'a-rules'
  profiles.items[2].file = 'a-rules.yaml'
  groupNames.splice(0, groupNames.length, 'Work proxy')
  files.clear()
  files.set('a', 'rules: ["MATCH,DIRECT"]')
  files.set('a-rules', 'prepend: ["DOMAIN,old.example,DIRECT"]')
  files.set('b-rules', 'append: []')
  root = createRoot(host)
  await act(async () => root.render(page))
})

afterEach(async () => {
  await act(async () => root.unmount())
  vi.unstubAllGlobals()
})

function byText(selector: string, label: string) {
  const found = Array.from(
    document.querySelectorAll<HTMLElement>(selector),
  ).find((el) => el.textContent?.trim() === label)
  if (!found)
    throw new Error(`Missing ${label} on ${document.body.textContent}`)
  return found
}

async function selectProtocol(from: string, to: string) {
  await act(async () => {
    byText('[role=combobox]', from).dispatchEvent(
      new MouseEvent('mousedown', { bubbles: true }),
    )
  })
  await act(async () => byText('[role=option]', to).click())
}

async function search(
  text: string,
  input = host.querySelector<HTMLInputElement>('input[type=text]')!,
) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      'value',
    )!.set!.call(input, text)
    input.dispatchEvent(new Event('input', { bubbles: true }))
  })
}

const records = [
  {
    id: 'one',
    metadata: {
      network: 'tcp',
      host: 'alpha.example.co.uk',
      destinationPort: '443',
      sourceIP: '2001:db8::1',
      sourcePort: '2345',
      process: 'browser',
      processPath: '/bin/browser',
      destinationIP: '192.0.2.1',
    },
  },
  {
    id: 'two',
    metadata: {
      network: 'udp',
      host: 'beta.example',
      process: 'other',
      destinationIP: '192.0.2.2',
    },
  },
]

it('combines protocol with search across layouts and keeps batch actions unfiltered', async () => {
  await act(async () => socket.send(records))
  expect(host.textContent).toContain('alpha.example.co.uk')
  expect(host.textContent).toContain('beta.example')
  await selectProtocol('All', 'TCP')
  expect(host.textContent).not.toContain('beta.example')
  for (const term of ['alpha', 'browser', '192.0.2.1']) {
    await search(term)
    expect(host.textContent).toContain('alpha.example.co.uk')
  }
  await search('other')
  expect(host.textContent).not.toContain('beta.example')
  expect(host.textContent).not.toContain('alpha.example.co.uk')
  await selectProtocol('TCP', 'UDP')
  expect(host.textContent).toContain('beta.example')
  await act(async () =>
    byText('title', shared.actions.listView).closest('button')!.click(),
  )
  expect(host.textContent).toContain('beta.example')
  await act(async () => root.render(null))
  await act(async () => root.render(page))
  expect(host.textContent).toContain('beta.example')
  expect(host.textContent).not.toContain('alpha.example.co.uk')
  vi.mocked(Date.now).mockReturnValue(snapshotTime + 900)
  await act(async () => byText('button', shared.actions.closeAll).click())

  expect(closeAll).toHaveBeenCalledOnce()
  await act(async () => byText('button', 'Closed 2').click())
  expect(host.textContent).toContain('beta.example')
  expect(host.textContent).not.toContain('alpha.example.co.uk')
  await act(async () =>
    byText('title', shared.actions.tableView).closest('button')!.click(),
  )
  await search('alpha')
  expect(host.textContent).not.toContain('alpha.example.co.uk')
  await selectProtocol('UDP', 'TCP')
  expect(host.textContent).toContain('alpha.example.co.uk')
  await act(async () => byText('button', shared.actions.clear).click())
  expect(host.textContent).toContain('Closed 0')
  await act(async () => root.render(null))
  vi.resetModules()
  const { default: ReloadedPage } = await import('@/pages/connections')
  await act(async () => root.render(<ReloadedPage />))
  expect(byText('[role=combobox]', 'All')).toBeTruthy()
  await act(async () => root.render(page))
  await selectProtocol('TCP', 'All')
}, 20000)

async function openRules(cell = 'alpha.example.co.uk:443') {
  await act(async () => socket.send(records))
  await act(async () => byText('div', cell).click())
  await act(async () => {
    byText('button', 'Configure rule…').click()
    await import('tldts')
  })
  await vi.waitFor(() =>
    expect(document.querySelector('input[role=combobox]:enabled')).toBeTruthy(),
  )
}

async function choosePolicy(policy: string) {
  await act(async () => {
    document
      .querySelector('input[role=combobox]')!
      .dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
  })
  await act(async () => byText('[role=option]', policy).click())
}

it('adds only the chosen domain to the active rule extension, before older rules', async () => {
  await openRules()
  await choosePolicy(proxies.components.enums.policies.DIRECT)
  await act(async () => byText('button', 'Add and apply').click())
  expect(load(files.get('a-rules')!)).toEqual({
    prepend: ['DOMAIN,alpha.example.co.uk,DIRECT', 'DOMAIN,old.example,DIRECT'],
  })
  expect(files.get('a')).toBe('rules: ["MATCH,DIRECT"]')
  expect(files.get('b-rules')).toBe('append: []')
})

it('opens the selected destination and updates it in place, retaining options and unrelated extension data', async () => {
  files.set(
    'a-rules',
    `prepend: ["DOMAIN,old.example,REJECT"]
append:
  - DOMAIN,elsewhere.example,DIRECT
  - IP-CIDR,192.0.2.1/32,Retired group,no-resolve
  - IP-CIDR,192.0.2.1/32,DIRECT
delete: ["MATCH,Old group"]
custom: keep`,
  )
  await openRules('192.0.2.1:443')
  expect(document.body.textContent).toContain(
    connections.ruleDialog.policyUnavailable,
  )
  expect(byText('button', 'Save and apply')).toHaveProperty('disabled', true)
  await choosePolicy('Work proxy')
  await act(async () => byText('button', 'Save and apply').click())
  expect(load(files.get('a-rules')!)).toEqual({
    prepend: ['DOMAIN,old.example,REJECT'],
    append: [
      'DOMAIN,elsewhere.example,DIRECT',
      'IP-CIDR,192.0.2.1/32,Work proxy,no-resolve',
    ],
    delete: ['MATCH,Old group'],
    custom: 'keep',
  })
})

it.each(['active profile', 'rule extension', 'rule file'])(
  'aborts when the %s changes before applying a rule',
  async (change) => {
    await openRules()
    await choosePolicy(proxies.components.enums.policies.REJECT)
    if (change === 'active profile') profiles.current = 'b'
    if (change === 'rule extension') profiles.items[0].option!.rules = 'b-rules'
    if (change === 'rule file') profiles.items[2].file = 'replaced.yaml'
    const before = new Map(files)
    await act(async () => byText('button', 'Add and apply').click())
    expect(files).toEqual(before)
    expect(document.body.textContent).toContain(
      connections.ruleDialog.profileChanged,
    )
  },
)

it.each([
  ['other', 'PROCESS-NAME,other,REJECT'],
  ['browser', 'PROCESS-PATH,/bin/browser,REJECT'],
])(
  'prefers the path and falls back to the name for %s',
  async (process, expected) => {
    await openRules(process)
    expect(document.querySelector('input[type=radio][value=name]')).toBeNull()
    await choosePolicy(proxies.components.enums.policies.REJECT)
    await act(async () => byText('button', 'Add and apply').click())
    expect(load(files.get('a-rules')!)).toEqual({
      prepend: [expected, 'DOMAIN,old.example,DIRECT'],
    })
  },
)

it('rejects a group removed since the last proxy refresh', async () => {
  await openRules()
  await choosePolicy('Work proxy')
  groupNames.length = 0
  const before = new Map(files)
  await act(async () => byText('button', 'Add and apply').click())
  expect(files).toEqual(before)
  expect(document.body.textContent).toContain(
    connections.ruleDialog.policyUnavailable,
  )
})

it('rejects unrelated suffixes and resolves a multi-label public suffix to the registrable domain', async () => {
  await openRules()
  await act(async () =>
    byText('label', connections.ruleDialog.allSubdomains).click(),
  )
  await choosePolicy(proxies.components.enums.policies.DIRECT)
  await search(
    'other.example',
    document.querySelector<HTMLInputElement>(
      '[role=dialog] input[type=text]:not([role=combobox])',
    )!,
  )
  expect(document.body.textContent).toContain(
    connections.ruleDialog.invalidDomain,
  )
  expect(byText('button', 'Add and apply')).toHaveProperty('disabled', true)
  await act(async () =>
    byText(
      'label',
      'Root domain and all its subdomains (example.co.uk)',
    ).click(),
  )
  await choosePolicy(proxies.components.enums.policies.REJECT)
  files.set('a-rules', 'append: ["DOMAIN,concurrent.example,DIRECT"]')
  await act(async () => byText('button', 'Add and apply').click())
  expect(load(files.get('a-rules')!)).toEqual({
    prepend: ['DOMAIN-SUFFIX,example.co.uk,REJECT'],
    append: ['DOMAIN,concurrent.example,DIRECT'],
  })
})

it('validates the IPv6 prefix before writing a source condition', async () => {
  await openRules('2001:db8::1:2345')
  await choosePolicy(proxies.components.enums.policies.DIRECT)
  const input = document.querySelector<HTMLInputElement>(
    '[role=dialog] input[type=text]:not([role=combobox])',
  )!
  expect(input.value).toBe('2001:db8::1/128')
  await search('2001:db8::/129', input)
  expect(document.body.textContent).toContain(connections.ruleDialog.invalidIp)
  expect(byText('button', 'Add and apply')).toHaveProperty('disabled', true)
  await search('2001:db8::/64', input)
  await act(async () => byText('button', 'Add and apply').click())
  expect(load(files.get('a-rules')!)).toEqual({
    prepend: ['SRC-IP-CIDR,2001:db8::/64,DIRECT', 'DOMAIN,old.example,DIRECT'],
  })
})

it('uses a localized label for all protocols', async () => {
  i18n.addResourceBundle('zh', 'translation', { connections: zhConnections })
  await act(async () => {
    await i18n.changeLanguage('zh')
  })
  expect(byText('[role=combobox]', '全部')).toBeTruthy()
})
