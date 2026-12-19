import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import type { HostStatus } from './useHostStatus'

beforeEach(() => {
  vi.useFakeTimers()
  vi.stubGlobal('location', { search: '' })
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.resetModules()
})

it('provides the release panel with its window, display and version fields', async () => {
  const { answer } = await import('./preview')
  const settings = answer('get_settings')
  const version = answer('app_version')
  await vi.advanceTimersByTimeAsync(350)
  expect(await settings).toMatchObject({
    window: { startMinimised: false, tray: false },
    screen: { tabletFirst: false, cluster: false, refreshRate: '60' },
    graphics: { frameRate: '60' },
    sound: { spatial: true },
    mobileWebUi: false,
  })
  expect(await version).toBe(__WESTPLAY_VERSION__)
})

it('cancels only the account that signs out during a preview sign-in', async () => {
  const { answer, subscribe } = await import('./preview')
  const status: HostStatus[] = []
  const stop = subscribe('host-status', (event) => status.push(event as HostStatus))
  const start = Promise.all([answer('qq_music_sign_in'), answer('kugou_sign_in')])
  await vi.advanceTimersByTimeAsync(500)
  await start
  expect(status.at(-1)?.webLogins.qqMusic.signingIn).toBe(true)
  expect(status.at(-1)?.kugouSigningIn).toBe(true)
  const cancel = answer('qq_music_sign_out')
  await vi.advanceTimersByTimeAsync(3000)
  await cancel
  expect(status.at(-1)?.webLogins.qqMusic).toEqual({ signedIn: false, signingIn: false })
  expect(status.at(-1)).toMatchObject({ kugouSignedIn: true, kugouSigningIn: false })
  stop()
})
