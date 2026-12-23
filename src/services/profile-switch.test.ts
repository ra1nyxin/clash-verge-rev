import { expect, it } from 'vitest'

import { profileSwitch } from './profile-switch'

it('keeps the last profile selected after leaving and reopening the page during a switch', async () => {
  let selected = 'A'
  let release!: () => void
  const first = new Promise<void>((resolve) => {
    release = resolve
  })
  const leave = profileSwitch.subscribe(() => {})
  const pending = profileSwitch.select('B', async () => {
    await first
    selected = 'B'
  })
  const done = profileSwitch.select('A', async () => {
    selected = 'A'
  })
  leave()
  expect(profileSwitch.target()).toBe('A')

  release()
  await Promise.all([pending, done])
  expect(selected).toBe('A')
  expect(profileSwitch.target()).toBeNull()
})
