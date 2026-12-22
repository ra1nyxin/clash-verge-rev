import {
  Alert,
  Button,
  FormHelperText,
  Stack,
  TextField,
  Typography,
} from '@mui/material'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { BaseDialog } from '@/components/base/base-dialog'
import { TooltipIcon } from '@/components/base/base-tooltip-icon'
import { openExternalUrl } from '@/utils/open-external-url'

import { SettingItem } from './setting-comp'

type Label =
  keyof typeof import('@/locales/en/settings.json').modals.subscriptionSync
interface Status {
  state: Label
  choices: string[]
  bound: boolean
}
type Action =
  | { kind: 'status' | 'sync' | 'pull' | 'push' | 'unbind' }
  | { kind: 'bind'; token: string; password: string; id?: string }

const confirmations = {
  push: { title: 'pushTitle', body: 'pushInfo', ok: 'overwrite' },
  pull: { title: 'pullTitle', body: 'pullInfo', ok: 'overwrite' },
  unbind: { title: 'remove', body: 'removeInfo', ok: 'confirm' },
} as const

const request = (action: Action) =>
  invoke<Status>('subscription_sync', { action })

export function SubscriptionSyncSetting() {
  const { t } = useTranslation()
  const label = (key: Label) => t(`settings.modals.subscriptionSync.${key}`)
  const [status, setStatus] = useState<Status>()
  const [open, setOpen] = useState(false)
  const [active, setActive] = useState<Action['kind']>()
  const busy = !!active
  const [failed, setFailed] = useState(false)
  const [auth, setAuth] = useState(false)
  const [pending, setPending] = useState<keyof typeof confirmations>()
  const runningRef = useRef(false)
  const cancel = () => {
    if (!runningRef.current) setPending(undefined)
  }
  const [token, setToken] = useState('')
  const [password, setPassword] = useState('')
  const bound = status?.bound
  const conflict = status?.state === 'conflict'

  useEffect(() => {
    let alive = true
    const subscription = listen<Status>('subscription-sync', ({ payload }) => {
      if (alive) {
        setPending(undefined)
        setStatus(payload)
      }
    })
    void subscription
      .then(() => request({ kind: 'status' }))
      .then((value) => {
        if (alive) setStatus(value)
      })
      .catch(() => {
        if (alive) setStatus({ state: 'storage', bound: false, choices: [] })
      })
    return () => {
      alive = false
      void subscription.then((off) => off()).catch(() => {})
    }
  }, [])

  const clear = () => {
    setFailed(false)
    setToken('')
    setPassword('')
    setAuth(false)
    setPending(undefined)
  }
  const close = () => {
    if (runningRef.current || pending) return
    clear()
    setOpen(false)
  }
  const run = async (action: Action) => {
    if (runningRef.current || (pending && action.kind !== pending)) return
    runningRef.current = true
    setActive(action.kind)
    try {
      const result = await request(action)
      setStatus(result)
      if (result.state !== 'choose') clear()
    } catch {
      setStatus({ state: 'storage', bound: !!bound, choices: [] })
      clear()
    } finally {
      runningRef.current = false
      setActive(undefined)
    }
  }
  const bind = (id?: string) =>
    run({ kind: 'bind', token: token.trim(), password, id })
  const message = status ? label(status.state) : ''
  const ready = !!token.trim() && !!password && !busy
  return (
    <>
      <SettingItem
        label={label('title')}
        extra={<TooltipIcon title={label('scope')} sx={{ opacity: 0.7 }} />}
        secondary={conflict ? label('conflictLabel') : undefined}
        onClick={() => setOpen(true)}
      />
      <BaseDialog
        open={open}
        title={label('title')}
        disableOk
        onCancel={close}
        onClose={close}
        cancelBtn={conflict ? label('later') : t('shared.actions.close')}
        contentSx={{ width: { xs: 340, sm: 480 } }}
      >
        <Stack spacing={2} sx={{ pt: 1 }}>
          {!conflict && (
            <div>
              <Typography variant="body2">{label('description')}</Typography>
              <Typography variant="body2">{label('backupNote')}</Typography>
            </div>
          )}
          {busy ? (
            <Alert severity="info">
              {label(active === 'unbind' ? 'disconnecting' : 'syncing')}
            </Alert>
          ) : (
            message && (
              <Alert
                severity={
                  status?.state === 'synced'
                    ? 'success'
                    : ['waiting', 'unbound'].includes(status?.state ?? '')
                      ? 'info'
                      : 'warning'
                }
              >
                {message}
              </Alert>
            )
          )}
          {conflict && !auth && (
            <>
              <Button
                variant="outlined"
                disabled={busy}
                loading={active === 'push'}
                onClick={() => setPending('push')}
              >
                {label('push')}
              </Button>
              <Button
                variant="outlined"
                disabled={busy}
                loading={active === 'pull'}
                onClick={() => setPending('pull')}
              >
                {label('pull')}
              </Button>
            </>
          )}
          {status && (!bound || auth) && (
            <>
              <div>
                <Stack
                  direction="row"
                  spacing={1}
                  sx={{ alignItems: 'center' }}
                >
                  <TextField
                    fullWidth
                    slotProps={{
                      htmlInput: {
                        'aria-describedby': 'subscription-token-help',
                      },
                    }}
                    type="password"
                    disabled={busy}
                    autoComplete="off"
                    label="GitHub Token"
                    value={token}
                    onChange={(e) => setToken(e.target.value)}
                  />
                  <Button
                    sx={{ flexShrink: 0, textTransform: 'none' }}
                    disabled={busy}
                    onClick={() => {
                      setFailed(false)
                      void openExternalUrl(
                        'https://github.com/settings/tokens/new?scopes=gist&description=Clash%20Verge',
                      ).catch(() => setFailed(true))
                    }}
                  >
                    {label('getToken')}
                  </Button>
                </Stack>
                <FormHelperText
                  id="subscription-token-help"
                  sx={{ mx: '14px' }}
                >
                  {label('tokenHint')}
                </FormHelperText>
              </div>
              {failed && <Alert severity="error">{label('openFailed')}</Alert>}
              <TextField
                type="password"
                disabled={busy}
                autoComplete="new-password"
                label={label('password')}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              {status.choices.length > 0 ? (
                status.choices.map((id) => (
                  <Button key={id} disabled={!ready} onClick={() => bind(id)}>
                    Gist {id}
                  </Button>
                ))
              ) : (
                <Button
                  variant="contained"
                  loading={active === 'bind'}
                  disabled={!ready}
                  onClick={() => bind()}
                >
                  {label(bound ? 'verify' : 'connect')}
                </Button>
              )}
            </>
          )}
          {bound && (
            <>
              {!auth && !conflict && (
                <Button
                  variant="contained"
                  loading={active === 'sync'}
                  disabled={busy}
                  onClick={() => run({ kind: 'sync' })}
                >
                  {label('sync')}
                </Button>
              )}
              {!auth && (
                <Button disabled={busy} onClick={() => setAuth(true)}>
                  {label('verify')}
                </Button>
              )}
              <Button
                disabled={busy}
                color="error"
                loading={active === 'unbind'}
                onClick={() => setPending('unbind')}
              >
                {label('remove')}
              </Button>
            </>
          )}
        </Stack>
      </BaseDialog>
      {pending && (
        <BaseDialog
          open
          title={label(confirmations[pending].title)}
          cancelBtn={t('shared.actions.cancel')}
          okBtn={label(confirmations[pending].ok)}
          loading={busy}
          onCancel={cancel}
          onClose={cancel}
          onOk={() => run({ kind: pending })}
        >
          <Typography variant="body2">
            {label(confirmations[pending].body)}
          </Typography>
        </BaseDialog>
      )}
    </>
  )
}
