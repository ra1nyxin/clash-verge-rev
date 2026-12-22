// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import i18n from 'i18next'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { initReactI18next } from 'react-i18next'
import { expect, test, vi } from 'vitest'

import { DnsPrivacy } from '@/components/setting/mods/dns-privacy'
import settings from '@/locales/zh/settings.json'
import type { Preview } from '@/services/dns-privacy'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/services/query-client', () => ({ revalidateQueries: vi.fn() }))
vi.mock('@/components/setting/mods/dns-viewer', () => ({
  DnsViewer: () => null,
}))

test.each([
  { mode: 'keep', advanced: false },
  { mode: 'opt out', advanced: true },
])('$mode for a custom profile when optimizing DNS', async ({ advanced }) => {
  vi.mocked(invoke).mockReset()
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  await i18n
    .use(initReactI18next)
    .init({ lng: 'zh', resources: { zh: { translation: { settings } } } })
  const host = document.body.appendChild(document.createElement('div'))
  const root = createRoot(host)
  const preview: Preview = {
    token: 'T',
    sharedChanged: true,
    verified: false,
    runtime: null,
    plan: {
      fields: [
        {
          path: 'dns.nameserver',
          before: advanced
            ? ['https://dns.alidns.com/dns-query']
            : ['192.0.2.3'],
          after: ['https://dns.google/dns-query'],
          status: advanced ? 'safe' : 'risk',
          reasons: advanced ? [] : ['plaintext'],
        },
      ],
      shared: advanced
        ? {}
        : {
            dns: {
              nameserver: [
                'https://dns.google/dns-query',
                'https://doh.pub/dns-query',
              ],
            },
          },
      tun: {},
    },
    profiles: [
      {
        uid: 'a',
        name: 'Office',
        current: true,
        enabled: true,
        special: true,
        pinned: true,
        pending: false,
        original: { dns: { enable: false } },
        before: {
          dns: {
            enable: true,
            'enhanced-mode': 'fake-ip',
            'fake-ip-range': '198.18.0.1/16',
            ipv6: true,
            'fallback-filter': { geoip: true },
          },
        },
        after: { dns: { enable: true } },
      },
    ],
  }
  if (!advanced)
    preview.plan.fields.push(
      {
        path: 'tun.enable',
        before: true,
        after: true,
        status: 'safe',
        reasons: [],
      },
      {
        path: 'tun.dns-mode',
        before: 'custom',
        after: 'custom',
        status: 'unknown',
        reasons: ['hijack'],
      },
      {
        path: 'tun.strict-route',
        before: false,
        after: false,
        status: 'notice',
        reasons: ['strictRoute'],
      },
    )
  if (!advanced) {
    for (const uid of ['b', 'c']) {
      preview.profiles.push({
        ...preview.profiles[0]!,
        uid,
        name: uid,
        current: false,
        special: false,
        pinned: false,
      })
    }
  }
  vi.mocked(invoke).mockResolvedValueOnce(preview)
  if (!advanced)
    vi.mocked(invoke)
      .mockResolvedValueOnce('unsupported')
      .mockResolvedValueOnce('timeout')
  vi.mocked(invoke).mockResolvedValueOnce({
    saved: advanced ? ['a'] : ['b', 'c'],
    verified: advanced,
    runtime: advanced
      ? {
          ...preview.plan,
          fields: [
            {
              path: 'tun.dns-hijack',
              before: ['any:53'],
              after: ['any:53'],
              status: 'risk',
              reasons: ['tcp'],
            },
          ],
        }
      : null,
    listener_unverified: false,
  })
  const button = (label: string) =>
    Array.from(document.querySelectorAll('button')).find((el) =>
      el.textContent.includes(label),
    )!
  try {
    await act(async () => root.render(<DnsPrivacy openTun={() => {}} />))
    await act(async () => button('检查').click())
    const dialog = document.querySelector('[role="dialog"]')!
    expect(dialog.textContent).toContain('DNS 加密')
    expect(dialog.textContent).not.toContain('可以优化')
    expect(dialog.textContent).not.toContain('共享配置')
    expect(dialog.textContent).toContain(
      advanced ? '无法确认是否已加密' : '明文解析',
    )
    expect(dialog.textContent).not.toContain(settings.dnsPrivacy.safe)
    expect(dialog.textContent?.includes('DNS 接管')).toBe(!advanced)
    expect(dialog.textContent).not.toContain('严格路由')
    expect(dialog.textContent).toContain('自动')
    expect(
      dialog
        .querySelector('[aria-label*="阿里云和腾讯"]')
        ?.getAttribute('aria-label'),
    ).toMatch(/自动.*按需.*可多选.*可能改变解析结果和出口/)
    expect(dialog.textContent).not.toContain('Office')
    expect(button('一键优化').disabled).toBe(false)
    expect(invoke).toHaveBeenCalledTimes(1)
    expect(button('测试连通性').disabled).toBe(advanced)
    expect(dialog.querySelector('[aria-label*="example.com"]')).toBeNull()
    expect(dialog.querySelector('[aria-label="不支持测试"]')).toBeNull()
    if (!advanced) {
      expect(dialog.textContent).toContain(
        settings.dnsPrivacy.interceptionUnknown,
      )
      await act(async () => button('测试连通性').click())
      expect(dialog.textContent).toContain('腾讯 · 不支持测试')
      expect(dialog.textContent).toContain('Google · 超时')
      await act(async () => button('高级设置').click())
      await act(async () => button('对比配置').click())
      expect(
        dialog.querySelector('[aria-label="当前风险 · 明文解析"]'),
      ).toBeTruthy()
    }
    if (advanced) {
      await act(async () => button('高级设置').click())
      await act(async () => button('订阅管理').click())
      expect(dialog.textContent).toContain('Office')
      expect(dialog.querySelector('[aria-label*="已固定"]')).toBeTruthy()
      const picker = dialog.querySelector<HTMLElement>(
        '[role="combobox"][aria-label*="Office"]',
      )!
      expect(picker.textContent).toContain('保持现状')
      await act(async () => {
        picker.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
      })
      expect(
        Array.from(
          document.querySelectorAll('[role="option"]'),
          (option) => option.textContent,
        ),
      ).toEqual(['保持现状', '使用优化设置', '使用订阅 DNS'])
      await act(async () =>
        document
          .querySelector<HTMLElement>('[role="option"][data-value="false"]')!
          .click(),
      )
      await act(async () =>
        dialog
          .querySelector<HTMLButtonElement>('button[aria-label*="对比配置"]')!
          .click(),
      )
      expect(dialog.querySelector('table')?.textContent).toContain(
        '内置 DNS开启关闭',
      )
      const comparison = dialog.querySelector('table')!
      for (const label of ['增强模式', 'Fake IP 范围', 'IPv6', 'GeoIP 过滤']) {
        expect(comparison.textContent).toContain(label)
      }
      expect(comparison.textContent).not.toContain('dns.enhanced-mode')
      const technical = Array.from(dialog.querySelectorAll('summary')).find(
        (summary) => summary.textContent === '技术详情',
      )!
      await act(async () => {
        const toggled = new Promise((resolve) =>
          technical.parentElement!.addEventListener('toggle', resolve, {
            once: true,
          }),
        )
        technical.click()
        await toggled
      })
      expect(dialog.textContent).toContain('dns.enhanced-mode')
      expect(dialog.querySelector('table')?.textContent).toContain('当前更改后')
      expect(dialog.textContent).toContain('订阅提供的设置')
      await act(async () => button('对比配置').click())
      expect(
        Array.from(dialog.querySelectorAll('table')).find((table) =>
          table.textContent.includes('主 DNS'),
        )?.textContent,
      ).toContain('当前更改后')
      expect(
        Array.from(dialog.querySelectorAll('table')).find((table) =>
          table.textContent.includes('主 DNS'),
        )?.textContent,
      ).toContain('阿里云 (DoH)Google (DoH)')
      expect(
        dialog.querySelector(`[aria-label="${settings.dnsPrivacy.safe}"]`),
      ).toBeNull()
      expect(button('一键优化').disabled).toBe(false)
    }
    await act(async () => button('一键优化').click())
    expect(invoke).toHaveBeenCalledTimes(advanced ? 2 : 4)
    expect(invoke).toHaveBeenLastCalledWith(
      'apply_dns_privacy',
      expect.objectContaining({
        token: 'T',
        options: {
          presets: [],
          strengthenTun: false,
          restoreCertificate: false,
        },
        choices: advanced ? [{ uid: 'a', enabled: false }] : [],
      }),
    )
    expect(dialog.textContent).toContain(
      advanced ? '已为 1 个订阅保存 DNS 设置' : '已为 2 个订阅保存 DNS 设置',
    )
    expect(dialog.textContent).toContain(
      advanced ? '当前订阅已应用新设置' : '当前订阅继续使用原来的 DNS',
    )
    expect(dialog.textContent).not.toContain(settings.dnsPrivacy.unverified)
    if (advanced) expect(dialog.textContent).toContain('接管不完整')
    if (!advanced) {
      for (const current of [true, false]) {
        const profiles = preview.profiles.slice(1)
        vi.mocked(invoke)
          .mockResolvedValueOnce({
            ...preview,
            profiles: [{ ...profiles[0]!, current }, profiles[1]],
          })
          .mockResolvedValueOnce({
            saved: ['b', 'c'],
            verified: false,
            runtime: null,
            listener_unverified: false,
          })
        await act(async () => button('重新检查').click())
        await act(async () => button('一键优化').click())
        expect(dialog.textContent).toContain('已为 2 个订阅保存 DNS 设置')
        expect(
          dialog.textContent?.includes(settings.dnsPrivacy.unverified),
        ).toBe(current)
        expect(dialog.textContent).not.toContain(
          settings.dnsPrivacy.currentKept,
        )
      }
    }
    const tunPreview: Preview = {
      ...preview,
      profiles: advanced ? [] : preview.profiles,
      sharedChanged: false,
      plan: {
        shared: {},
        tun: {},
        fields: [
          {
            path: 'tun.dns-hijack',
            status: 'risk',
            reasons: ['tcp'],
            before: ['any:53'],
            after: ['any:53', 'tcp://any:53'],
          },
        ],
      },
    }
    vi.mocked(invoke)
      .mockResolvedValueOnce(tunPreview)
      .mockResolvedValueOnce({
        saved: [],
        verified: true,
        runtime: { ...tunPreview.plan, fields: [] },
        listener_unverified: false,
      })
    await act(async () => button('重新检查').click())
    await act(async () => button('一键优化').click())
    expect(dialog.textContent).toContain('设置已保存')
    expect(dialog.textContent).toContain('虚拟网卡设置已生效')
    expect(dialog.textContent).not.toContain('当前订阅')
    vi.mocked(invoke).mockRejectedValueOnce('failed')
    await act(async () => button('重新检查').click())
    expect(dialog.querySelector('[role="alert"]')?.textContent).toContain(
      '检查 DNS 设置失败',
    )
    vi.mocked(invoke)
      .mockResolvedValueOnce(preview)
      .mockRejectedValueOnce('failed')
    await act(async () => button('重新检查').click())
    await act(async () => button('一键优化').click())
    expect(dialog.querySelector('[role="alert"]')?.textContent).toContain(
      '保存设置失败',
    )
    vi.mocked(invoke).mockResolvedValueOnce({
      ...tunPreview,
      plan: {
        ...tunPreview.plan,
        fields: [
          {
            path: 'dns.enable',
            before: true,
            after: true,
            status: 'safe',
            reasons: [],
          },
        ],
      },
    })
    await act(async () => button('重新检查').click())
    expect(button('一键优化').disabled).toBe(true)
    expect(button('测试连通性').disabled).toBe(true)
    expect(dialog.querySelector('[role="status"]')).toBeNull()
    expect(dialog.textContent).not.toContain('不支持测试')

    expect(dialog.textContent).not.toContain('将修改 0 项')
    await act(async () => button('对比配置').click())
    expect(dialog.textContent).toContain('未变更（1）')
    expect(dialog.textContent).not.toContain('暂无改动')
  } finally {
    await act(async () => root.unmount())
    host.remove()
    vi.unstubAllGlobals()
  }
})
