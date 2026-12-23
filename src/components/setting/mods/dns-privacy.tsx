import { ChevronRightRounded, ExpandMoreRounded } from '@mui/icons-material'
import {
  Accordion,
  AccordionSummary,
  AccordionDetails,
  MenuItem,
  Select,
  Box,
  Button,
  Checkbox,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControlLabel,
  IconButton,
  Typography,
} from '@mui/material'
import { type ReactNode, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import type { DialogRef } from '@/components/base'
import { Switch } from '@/components/base/base-switch'
import { TooltipIcon } from '@/components/base/base-tooltip-icon'
import {
  applyPrivacy,
  previewPrivacy,
  probePrivacy,
  runtimeStatus,
  probeTargets,
  providers,
  summarize,
  type Options,
  type Field,
  type Preview,
  type Provider,
} from '@/services/dns-privacy'
import { revalidateQueries } from '@/services/query-client'
import type { TranslationResources } from '@/types/generated/i18n-resources'

import { DnsViewer } from './dns-viewer'
import { SettingItem } from './setting-comp'

const defaults: Options = {
  presets: [],
  strengthenTun: false,
  restoreCertificate: false,
}
const errors = [
  'failed',
  'stale',
  'busy',
  'confirmation',
  'pending',
  'listenConflict',
  'restored',
  'restoreFailed',
] as const
function useLabels() {
  const { t } = useTranslation()
  return (
    key: keyof TranslationResources['translation']['settings']['dnsPrivacy'],
    n?: number | string,
  ) => t(`settings.dnsPrivacy.${key}` as const, { n })
}
type Row = Pick<Field, 'path' | 'before' | 'after'> &
  Partial<Pick<Field, 'status' | 'reasons'>>
const changed = (field: Row) =>
  JSON.stringify(field.before) !== JSON.stringify(field.after)

function profileRows(
  before: Record<string, unknown>,
  after: Record<string, unknown>,
  prefix = '',
): Row[] {
  return [...new Set([...Object.keys(before), ...Object.keys(after)])].flatMap(
    (key) => {
      const path = prefix + key
      const a = before[key],
        b = after[key]
      const mapping = (value: unknown): value is Record<string, unknown> =>
        !!value && typeof value === 'object' && !Array.isArray(value)
      if ((mapping(a) || a === undefined) && (mapping(b) || b === undefined)) {
        const rows = profileRows(a ?? {}, b ?? {}, path + '.')
        if (rows.length) return rows
      }
      return [{ path, before: a, after: b }]
    },
  )
}

function Disclosure({
  label,
  children,
}: {
  label: string
  children: () => ReactNode
}) {
  const [open, setOpen] = useState(false)
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>{label}</summary>
      {open && children()}
    </details>
  )
}

function Section({
  title,
  hint,
  children,
}: {
  title: string
  hint?: string
  children: ReactNode
}) {
  return (
    <Accordion
      slotProps={{ transition: { unmountOnExit: true } }}
      disableGutters
      elevation={0}
      sx={{
        bgcolor: 'transparent',
        '&:before': { display: 'none' },
        borderTop: 1,
        borderColor: 'divider',
      }}
    >
      <AccordionSummary
        expandIcon={<ExpandMoreRounded />}
        sx={{
          px: 0,
          '& .MuiAccordionSummary-content': {
            flexWrap: 'wrap',
            alignItems: 'center',
            gap: 1,
            mr: 1,
          },
        }}
      >
        <Typography component="span" variant="subtitle2">
          {title}
        </Typography>
        {hint && (
          <Typography component="span" variant="body2" color="text.secondary">
            {hint}
          </Typography>
        )}
      </AccordionSummary>
      <AccordionDetails sx={{ px: 0, pt: 0 }}>{children}</AccordionDetails>
    </Accordion>
  )
}

function useFieldName() {
  const { t: translate } = useTranslation()
  const t = useLabels()
  const names: Record<string, string> = {
    'dns.enable': t('dnsEnabled'),
    'dns.nameserver': t('primary'),
    'dns.default-nameserver': t('bootstrapServers'),
    'dns.fallback': t('fallback'),
    'dns.proxy-server-nameserver': t('proxyServers'),
    'dns.direct-nameserver': t('directServers'),
    'dns.nameserver-policy': t('policyServers'),
    'dns.proxy-server-nameserver-policy': t('proxyPolicy'),
    'dns.listen': translate('settings.modals.dns.fields.listen'),
    'dns.enhanced-mode': translate('settings.modals.dns.fields.enhancedMode'),
    'dns.fake-ip-range': translate('settings.modals.dns.fields.fakeIpRange'),
    'dns.fake-ip-range6': translate('settings.modals.dns.fields.fakeIpRange6'),
    'dns.fake-ip-filter-mode': translate(
      'settings.modals.dns.fields.fakeIpFilterMode',
    ),
    'dns.fake-ip-filter': translate(
      'settings.modals.dns.fields.fakeIpFilter.label',
    ),
    'dns.ipv6': translate('settings.modals.dns.fields.ipv6.label'),
    'dns.prefer-h3': translate('settings.modals.dns.fields.preferH3.label'),
    'dns.respect-rules': translate(
      'settings.modals.dns.fields.respectRules.label',
    ),
    'dns.use-hosts': translate('settings.modals.dns.fields.useHosts.label'),
    'dns.use-system-hosts': translate(
      'settings.modals.dns.fields.useSystemHosts.label',
    ),
    'dns.direct-nameserver-follow-policy': translate(
      'settings.modals.dns.fields.directPolicy.label',
    ),
    'dns.fallback-filter.geoip': translate(
      'settings.modals.dns.fields.geoipFiltering.label',
    ),
    'dns.fallback-filter.geoip-code': translate(
      'settings.modals.dns.fields.geoipCode',
    ),
    'dns.fallback-filter.ipcidr': translate(
      'settings.modals.dns.fields.fallbackIpCidr.label',
    ),
    'dns.fallback-filter.domain': translate(
      'settings.modals.dns.fields.fallbackDomain.label',
    ),
    'tun.enable': translate('settings.modals.tun.title'),
    'tun.dns-hijack': t('intercept'),
    'tun.auto-route': translate('settings.modals.tun.fields.autoRoute'),
    'tun.route-exclude-address': t('excluded'),
    'tun.dns-mode': t('mode'),
    'tun.strict-route': translate('settings.modals.tun.fields.strictRoute'),
    'tun.auto-redirect': translate('settings.modals.tun.fields.autoRedirect'),
  }
  return (path: string) => {
    if (Object.hasOwn(names, path)) return names[path]
    const [group, key, ...rule] = path.split('.')
    if (group === 'hosts')
      return [
        translate('settings.modals.dns.fields.hosts.label'),
        path.slice(6),
      ]
        .filter(Boolean)
        .join(' · ')
    return [
      names[group + '.' + key] ?? [group, key].filter(Boolean).join('.'),
      rule.join('.'),
    ]
      .filter(Boolean)
      .join(' · ')
  }
}
function providerFor(value: string) {
  return (Object.keys(providers) as Provider[]).find(
    (key) => providers[key] === value,
  )
}
function readable(value: unknown, t: ReturnType<typeof useLabels>): string {
  if (value == null) return t('unset')
  if (typeof value === 'boolean') return t(value ? 'on' : 'off')
  if (Array.isArray(value))
    return value.length
      ? value.map((v) => readable(v, t)).join('\n')
      : t('empty')
  if (typeof value !== 'string') return JSON.stringify(value)
  const provider = providerFor(value)
  return provider ? t(provider) + ' (DoH)' : value
}
function Fields({
  fields,
  singleColumn = false,
}: {
  fields: Row[]
  singleColumn?: boolean
}) {
  const t = useLabels()
  const fieldName = useFieldName()
  const reasons: Record<string, string> = {
    disabled: t('disabled'),
    plaintext: t('plaintext'),
    bootstrap: t('bootstrap'),
    inherits: t('inherits'),
    proxyLoop: t('proxyLoop'),
    certificate: t('skip'),
    ecs: t('ecs'),
    route: t('route'),
    presetSkipped: t('presetSkipped'),
    listen: t('listen'),
    filter: t('filter'),
    policy: t('policy'),
    targeted: t('targeted'),
    autoRoute: t('autoRoute'),
    exclusions: t('exclusions'),
    strictRoute: t('strictRoute'),
    autoRedirect: t('autoRedirect'),
    native: t('native'),
    hijack: t('interceptionUnknown'),
    tcp: t('tcp'),
  }
  const changes = fields.filter(changed)
  const unchanged = fields.filter((f) => !changed(f))
  const table = (rows: Row[], compare: boolean, raw = false) => (
    <Box
      component="table"
      sx={{
        width: '100%',
        tableLayout: 'fixed',
        borderCollapse: 'collapse',
        fontSize: 13,
        '& th, & td': {
          textAlign: 'left',
          verticalAlign: 'top',
          p: 0.75,
          borderBottom: 1,
          borderColor: 'divider',
        },
        '& thead': { color: 'text.primary', bgcolor: 'action.hover' },
        '& tbody th': { fontWeight: 500 },
        '& th:first-of-type': { width: compare ? '28%' : '40%' },
        '& td': {
          whiteSpace: 'pre-wrap',
          fontSize: 12.5,
          wordBreak: 'normal',
          overflowWrap: 'anywhere',
        },
      }}
    >
      <thead>
        <tr>
          <th>{t('field')}</th>
          <th>{t(compare ? 'before' : 'value')}</th>
          {compare && <th>{t('after')}</th>}
        </tr>
      </thead>
      <tbody>
        {rows.map((f) => {
          const hint = [
            ...(f.status === 'risk'
              ? [t(compare ? 'currentRisk' : 'risk')]
              : !f.reasons?.length &&
                  (f.status === 'unknown' || f.status === 'notice')
                ? [t(f.status)]
                : []),
            ...(f.reasons ?? []).map((r) => reasons[r] ?? t('unknown')),
          ].join(' · ')
          const format = (value: unknown) =>
            raw ? (JSON.stringify(value) ?? '—') : readable(value, t)
          return (
            <tr key={f.path}>
              <th scope="row">
                {raw ? f.path : fieldName(f.path)}
                {!raw && hint && (
                  <TooltipIcon
                    title={hint}
                    sx={{
                      p: 0.25,
                      fontSize: 16,
                      color:
                        f.status === 'risk' ? 'warning.main' : 'text.secondary',
                    }}
                  />
                )}
              </th>
              <td>{format(f.before)}</td>
              {compare && (
                <Box
                  component="td"
                  sx={{ bgcolor: 'action.selected', fontWeight: 600 }}
                >
                  {format(f.after)}
                </Box>
              )}
            </tr>
          )
        })}
      </tbody>
    </Box>
  )
  if (!fields.length)
    return <Typography variant="body2">{t('empty')}</Typography>
  return (
    <>
      {singleColumn
        ? table(fields, false)
        : changes.length
          ? table(changes, true)
          : null}
      {!singleColumn && unchanged.length > 0 && (
        <Disclosure label={t('unchanged', unchanged.length)}>
          {() => table(unchanged, false)}
        </Disclosure>
      )}
      <Disclosure label={t('technical')}>
        {() => table(fields, !singleColumn, true)}
      </Disclosure>
    </>
  )
}

export function DnsPrivacy({ openTun }: { openTun: () => void }) {
  const t = useLabels()
  const dnsRef = useRef<DialogRef>(null)
  const [advanced, setAdvanced] = useState(false)
  const [open, setOpen] = useState(false)
  const [options, setOptions] = useState(defaults)
  const [preview, setPreview] = useState<Preview>()
  const [busy, setBusy] = useState<'checking' | 'applying' | 'test'>()
  const [error, setError] = useState<(typeof errors)[number] | 'checkFailed'>()
  const [result, setResult] = useState<
    Awaited<ReturnType<typeof applyPrivacy>> & {
      currentKept: boolean
      feedback?: 'loaded' | 'tunApplied' | 'unverified'
    }
  >()
  const [probes, setProbes] = useState<
    Awaited<ReturnType<typeof probePrivacy>>[]
  >([])
  const [decisions, setDecisions] = useState(() => new Map<string, boolean>())
  const generationRef = useRef(0)
  const close = () => {
    if (busy === 'applying') return
    generationRef.current++
    setExpanded(undefined)
    setAdvanced(false)
    setOpen(false)
    setPreview(undefined)
  }
  const check = async (next: Options) => {
    const id = ++generationRef.current
    setOpen(true)
    setOptions(next)
    setBusy('checking')
    setError(undefined)
    setResult(undefined)
    setDecisions(new Map())
    setProbes([])
    try {
      const data = await previewPrivacy(next)
      if (id === generationRef.current) setPreview(data)
    } catch {
      if (id === generationRef.current) {
        setError('checkFailed')
        setPreview(undefined)
      }
    } finally {
      if (id === generationRef.current) setBusy(undefined)
    }
  }
  const profiles = preview?.profiles ?? []
  const summary = summarize(profiles, !!preview?.sharedChanged, decisions)

  const planned = preview?.plan.fields ?? []
  const changeCount = planned.filter(changed).length
  const footerStatus = busy
    ? t(busy === 'test' ? 'testing' : busy)
    : summary.blocked && t(summary.blocked)
  const dns = planned.filter((f) => !f.path.startsWith('tun.'))
  const tun = planned.filter((f) => f.path.startsWith('tun.'))
  const tunChanged = tun.some(changed)
  const hasChanges = summary.changed || preview?.sharedChanged || tunChanged
  const targets = preview ? probeTargets(preview.plan.shared) : []
  const canStrengthen = !tun.some((f) => f.reasons.includes('autoRoute'))
  const state = result ?? preview
  const fields = state?.runtime?.fields ?? planned
  const tunFields = fields.filter((f) => f.path.startsWith('tun.'))
  const details = state?.runtime && fields.length > 0 && (
    <Disclosure label={state.verified ? t('runtime') : t('candidate')}>
      {() => <Fields fields={fields} singleColumn />}
    </Disclosure>
  )
  const apply = async () => {
    if (!preview || busy || summary.blocked || !hasChanges) return
    setBusy('applying')
    try {
      const report = await applyPrivacy(options, preview.token, summary.choices)
      const current = profiles.find((p) => p.current)
      const currentSaved = current && report.saved.includes(current.uid)
      setResult({
        ...report,
        currentKept:
          !!current &&
          !currentSaved &&
          (preview.sharedChanged || report.saved.length > 0),
        feedback: !(currentSaved || tunChanged)
          ? undefined
          : !report.verified
            ? 'unverified'
            : currentSaved
              ? 'loaded'
              : 'tunApplied',
      })
    } catch (e) {
      setError(errors.find((code) => code === e) ?? 'failed')
    } finally {
      setPreview(undefined)
      setBusy(undefined)
      void revalidateQueries([
        ['getDnsOverride'],
        ['getVergeConfig'],
        ['getRuntimeConfig'],
      ])
    }
  }
  const test = async () => {
    const id = generationRef.current
    setBusy('test')
    setProbes([])
    const statuses = await Promise.all(
      targets.map((endpoint) =>
        probePrivacy(endpoint).catch(() => 'network' as const),
      ),
    )
    if (id === generationRef.current) {
      setProbes(statuses)
      setBusy(undefined)
    }
  }
  const [expanded, setExpanded] = useState<string>()
  const renderProfile = (p: Preview['profiles'][number]) => {
    const choice = p.special ? decisions.get(p.uid) : true
    const title = [p.name || p.uid, p.current && t('current')]
      .filter(Boolean)
      .join(' · ')
    if (p.pending)
      return (
        <Typography key={p.uid} color="error">
          {title} — {t('pending')}
        </Typography>
      )
    return (
      <Box
        key={p.uid}
        sx={{
          '& > li': { px: 0, gap: 0.5 },
          '& .MuiListItemText-root span': { minWidth: 0 },
        }}
      >
        <SettingItem
          label={
            <Typography
              component="span"
              variant="body2"
              noWrap
              sx={{ display: 'block' }}
              title={title}
            >
              {p.name || p.uid}
            </Typography>
          }
          extra={
            <>
              {p.current && (
                <Typography
                  component="span"
                  variant="caption"
                  sx={{ whiteSpace: 'nowrap', ml: 0.5, flexShrink: 0 }}
                >
                  {t('current')}
                </Typography>
              )}
              {p.pinned && <TooltipIcon title={t('pinned')} />}
            </>
          }
        >
          {p.special ? (
            <Select
              size="small"
              disabled={!!busy}
              inputProps={{ 'aria-label': title }}
              value={String(choice ?? 'keep')}
              sx={{
                minWidth: 110,
                flexShrink: 0,
                fontSize: 14,
                '& .MuiSelect-select': { py: 0.75 },
              }}
              onChange={({ target: { value: v } }) => {
                const updates = new Map(decisions)
                if (v === 'keep') updates.delete(p.uid)
                else updates.set(p.uid, v === 'true')
                setDecisions(updates)
              }}
            >
              <MenuItem value="keep">{t('keep')}</MenuItem>
              <MenuItem value="true">{t('enable')}</MenuItem>
              <MenuItem value="false">{t('disable')}</MenuItem>
            </Select>
          ) : (
            <Typography variant="body2">{t('enable')}</Typography>
          )}
          <IconButton
            size="small"
            aria-label={t('compare') + ' · ' + title}
            aria-expanded={expanded === p.uid}
            onClick={() => setExpanded(expanded === p.uid ? undefined : p.uid)}
          >
            {expanded === p.uid ? (
              <ExpandMoreRounded />
            ) : (
              <ChevronRightRounded />
            )}
          </IconButton>
        </SettingItem>
        {expanded === p.uid && (
          <>
            <Fields
              fields={profileRows(
                p.before,
                choice === undefined ? p.before : choice ? p.after : p.original,
              )}
            />
            {p.special && (
              <Disclosure label={t('original')}>
                {() => (
                  <Fields
                    fields={profileRows(p.original, p.original)}
                    singleColumn
                  />
                )}
              </Disclosure>
            )}
          </>
        )}
      </Box>
    )
  }
  const fieldName = useFieldName()
  const strengthen =
    canStrengthen &&
    tun.find((f) =>
      f.reasons.some((r) =>
        ['strictRoute', 'autoRedirect', 'native'].includes(r),
      ),
    )
  const keeping = profiles.some(
    (p) => p.special && !p.pending && !decisions.has(p.uid),
  )
  const statusRow = (kind: 'encryption' | 'takeover', group: Field[]) => {
    if (!group.length) return null
    const label = t(kind)
    const hint = t(kind === 'encryption' ? 'encryptionHint' : 'takeoverHint')
    const status = runtimeStatus(!!state?.verified, group)
    const reasons = group
      .filter((field) => field.status === status)
      .flatMap((field) => field.reasons)
    const reason = (
      [
        'disabled',
        'plaintext',
        'tcp',
        'certificate',
        'targeted',
        'autoRoute',
        'exclusions',
        'hijack',
        'bootstrap',
        'proxyLoop',
        'ecs',
        'route',
        'filter',
        'policy',
        'presetSkipped',
        'strictRoute',
        'autoRedirect',
      ] as const
    ).find((key) => reasons.includes(key))
    const message = () => {
      if (reason === 'hijack') return t('interceptionUnknown')
      if (reason === 'tcp') return t('incomplete')
      if (reason === 'certificate') return t('skip')
      if (reason === 'strictRoute') return t('strictOff')
      if (reason === 'autoRedirect') return t('redirectOff')
      if (reason) return t(reason)
      if (status === 'unknown')
        return t(
          kind === 'encryption' ? 'encryptionUnknown' : 'interceptionUnknown',
        )
      return t(status)
    }
    return (
      <SettingItem label={label} extra={<TooltipIcon title={hint} />}>
        <Typography
          variant="body2"
          color={status === 'risk' ? 'warning.main' : 'text.secondary'}
        >
          {message()}
        </Typography>
      </SettingItem>
    )
  }
  return (
    <>
      <DnsViewer ref={dnsRef} />
      <SettingItem label={t('title')}>
        <Button
          endIcon={<ChevronRightRounded />}
          onClick={() => check(defaults)}
        >
          {t('check')}
        </Button>
      </SettingItem>
      <Dialog
        open={open}
        fullWidth
        maxWidth="xs"
        sx={{
          '& .MuiDialog-paper': {
            m: { xs: 1, sm: 4 },
            width: { xs: 'calc(100% - 16px)', sm: '100%' },
            maxHeight: 'calc(100% - 32px)',
          },
        }}
        onClose={close}
        aria-labelledby="privacy-title"
      >
        <DialogTitle id="privacy-title">
          {t('title')}{' '}
          <TooltipIcon
            title={[
              t('scope'),
              state &&
                !state.verified &&
                t(state.runtime ? 'candidate' : 'sharedConfig'),
            ]
              .filter(Boolean)
              .join(' · ')}
          />
        </DialogTitle>
        <DialogContent
          dividers
          sx={{
            fontSize: 14,
            overflowWrap: 'anywhere',
            '& summary': {
              cursor: 'pointer',
              py: 0.6,
              color: 'text.primary',
            },
            '& .MuiFormControlLabel-label': { fontSize: 14 },
          }}
        >
          {error && (
            <Typography
              role="alert"
              color="text.primary"
              sx={{ borderLeft: 3, borderColor: 'error.main', pl: 1 }}
            >
              {t(error)}
            </Typography>
          )}
          {state && (
            <>
              {result && (
                <strong role="status">
                  {result.saved.length
                    ? t(
                        result.saved.length === 1 ? 'savedOne' : 'saved',
                        result.saved.length,
                      )
                    : t('settingsSaved')}
                </strong>
              )}
              {result && (
                <>
                  {result.feedback && (
                    <Typography variant="body2">
                      {t(result.feedback)}
                    </Typography>
                  )}
                  {result.currentKept && (
                    <Typography variant="body2">{t('currentKept')}</Typography>
                  )}
                </>
              )}
              {fields.length > 0 &&
                statusRow(
                  'encryption',
                  fields.filter(
                    (f) => f.path.startsWith('dns.') && f.path !== 'dns.listen',
                  ),
                )}
              {tunFields.some((f) => f.status !== 'na') &&
                statusRow('takeover', tunFields)}
            </>
          )}
          {result?.listener_unverified && (
            <Typography variant="body2">{t('listenUnverified')}</Typography>
          )}
          {result && details}
          {preview && (
            <Box
              component="fieldset"
              disabled={!!busy}
              sx={{ p: 0, m: 0, minWidth: 0, border: 0 }}
            >
              {keeping && (
                <SettingItem
                  label={t('special')}
                  extra={<TooltipIcon title={t('keepHint')} />}
                >
                  <Typography variant="body2" color="text.secondary">
                    {t('keep')}
                  </Typography>
                </SettingItem>
              )}
              <SettingItem
                label={t('custom')}
                extra={<TooltipIcon title={t('smart')} />}
              >
                <Select<(Provider | 'automatic')[]>
                  MenuProps={{
                    slotProps: {
                      paper: { sx: { border: 1, borderColor: 'divider' } },
                    },
                  }}
                  multiple
                  displayEmpty
                  size="small"
                  disabled={!!busy}
                  value={options.presets}
                  inputProps={{ 'aria-label': t('custom') }}
                  sx={{ minWidth: 120, maxWidth: '55%' }}
                  renderValue={(list) =>
                    list.length
                      ? list.map((p) => t(p)).join(', ')
                      : t('automatic')
                  }
                  onChange={(e) => {
                    const list = e.target.value
                    if (Array.isArray(list))
                      void check({
                        ...options,
                        presets: list.includes('automatic')
                          ? []
                          : list.filter((p) => p !== 'automatic'),
                      })
                  }}
                >
                  <MenuItem value="automatic">{t('automatic')}</MenuItem>
                  {(Object.keys(providers) as Provider[]).map((provider) => (
                    <MenuItem key={provider} value={provider}>
                      <Checkbox
                        checked={options.presets.includes(provider)}
                        size="small"
                      />
                      {t(provider)}
                    </MenuItem>
                  ))}
                </Select>
              </SettingItem>
              {dns.some((f) => f.reasons.includes('presetSkipped')) && (
                <Typography variant="body2" color="warning.main">
                  {t('presetSkipped')}
                </Typography>
              )}
              <Button
                fullWidth
                aria-expanded={advanced}
                sx={{
                  justifyContent: 'space-between',
                  px: 2,
                  py: 1,
                  color: 'text.primary',
                }}
                endIcon={
                  advanced ? <ExpandMoreRounded /> : <ChevronRightRounded />
                }
                onClick={() => setAdvanced(!advanced)}
              >
                {t('advanced')}
              </Button>
              {advanced && (
                <Box sx={{ px: 2 }}>
                  {strengthen && (
                    <SettingItem
                      label={fieldName(strengthen.path)}
                      extra={
                        <TooltipIcon
                          title={t(
                            strengthen.path === 'tun.strict-route'
                              ? 'strictRoute'
                              : strengthen.path === 'tun.auto-redirect'
                                ? 'autoRedirect'
                                : 'native',
                          )}
                        />
                      }
                    >
                      <Switch
                        checked={options.strengthenTun}
                        slotProps={{
                          input: { 'aria-label': fieldName(strengthen.path) },
                        }}
                        onChange={(_, checked) =>
                          check({ ...options, strengthenTun: checked })
                        }
                      />
                    </SettingItem>
                  )}
                  {dns.some((f) => f.reasons.includes('certificate')) && (
                    <FormControlLabel
                      label={t('restore')}
                      control={
                        <Checkbox
                          checked={options.restoreCertificate}
                          onChange={(_, checked) =>
                            check({ ...options, restoreCertificate: checked })
                          }
                        />
                      }
                    />
                  )}
                  {profiles.length > 0 && (
                    <Section
                      title={t('profiles')}
                      hint={String(profiles.length)}
                    >
                      <Typography variant="body2" color="text.secondary">
                        {t('warning')} <TooltipIcon title={t('warningHint')} />
                      </Typography>
                      {profiles.map(renderProfile)}
                    </Section>
                  )}
                  <Section
                    title={t('compare')}
                    hint={
                      changeCount ? t('changeCount', changeCount) : undefined
                    }
                  >
                    <Fields fields={planned} />
                    <Button
                      size="small"
                      sx={{ color: 'text.primary' }}
                      onClick={() => {
                        close()
                        dnsRef.current?.open()
                      }}
                    >
                      {t('shared')} ↗
                    </Button>
                    {tun.length > 0 && (
                      <Button
                        size="small"
                        sx={{ color: 'text.primary' }}
                        onClick={() => {
                          close()
                          openTun()
                        }}
                      >
                        {t('tun')} ↗
                      </Button>
                    )}
                  </Section>
                  {details}
                </Box>
              )}
              {decisions.size > 0 && (
                <Typography variant="caption">{t('reset')}</Typography>
              )}
            </Box>
          )}
        </DialogContent>
        {preview && !busy && probes.length > 0 && (
          <Box
            role="status"
            sx={{
              display: 'flex',
              justifyContent: 'flex-end',
              px: 3,
              flexWrap: 'wrap',
              columnGap: 2,
              pt: 1,
            }}
          >
            {probes.map((code, i) => {
              const key = providerFor(targets[i])
              if (!key) return null
              return (
                <Typography
                  variant="caption"
                  key={key}
                  color={
                    code === 'ok'
                      ? 'success.main'
                      : code === 'unsupported'
                        ? 'text.secondary'
                        : 'warning.main'
                  }
                >
                  {t(key)} · {t(code)}
                </Typography>
              )
            })}
          </Box>
        )}
        <DialogActions
          sx={{
            flexWrap: 'wrap',
            px: 2,
            py: 1.5,
            '& .MuiButton-text:not(.Mui-disabled)': { color: 'text.primary' },
          }}
        >
          {footerStatus && (
            <Typography
              sx={{ mr: 'auto', width: { xs: '100%', sm: 'auto' } }}
              variant="caption"
              role="status"
            >
              {footerStatus}
            </Typography>
          )}
          {preview && (
            <Button disabled={!!busy || !targets.length} onClick={test}>
              {t('test')}
            </Button>
          )}
          <Button disabled={busy === 'applying'} onClick={close}>
            {t(result ? 'done' : 'cancel')}
          </Button>
          {!preview && !busy && (
            <Button onClick={() => check(options)}>{t('again')}</Button>
          )}
          {preview && (
            <Button
              variant="contained"
              disabled={!!busy || !!summary.blocked || !hasChanges}
              onClick={apply}
            >
              {t('apply')}
            </Button>
          )}
        </DialogActions>
      </Dialog>
    </>
  )
}
