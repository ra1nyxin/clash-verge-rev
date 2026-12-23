// Keep the latest selection alive independently of the profile page and its listeners.
let active: Promise<void> | undefined
let queued: (() => Promise<void>) | undefined
let target: string | null = null
const listeners = new Set<() => void>()

function publish(uid: string | null) {
  target = uid
  listeners.forEach((listener) => listener())
}

async function run() {
  try {
    while (queued) {
      const next = queued
      queued = undefined
      await next()
    }
  } finally {
    active = undefined
    publish(null)
  }
}

export const profileSwitch = {
  subscribe(listener: () => void) {
    listeners.add(listener)
    return () => listeners.delete(listener)
  },
  target: () => target,
  select(uid: string, apply: () => Promise<void>) {
    if (active && uid === target) return active
    queued = apply
    publish(uid)
    active ??= run()
    return active
  },
}
