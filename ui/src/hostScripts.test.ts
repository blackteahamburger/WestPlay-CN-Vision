import { describe, expect, it } from 'vitest'
import appleMusic from '../../crates/host/src/apple_music.js?raw'
import appleMusicSignIn from '../../crates/host/src/apple_music_sign_in.js?raw'
import bilibili from '../../crates/host/src/bilibili.js?raw'
import qqMusic from '../../crates/host/src/qq_music.js?raw'
import cabSound from '../../crates/host/src/cab_sound.js?raw'
import radioHls from '../../crates/host/src/radio_hls.js?raw'
import radio from '../../crates/host/src/radio.js?raw'
import spotify from '../../crates/host/src/spotify.js?raw'
import webapp from '../../crates/host/src/webapp.js?raw'
import youtube from '../../crates/host/src/youtube.js?raw'
import youtubeMusic from '../../crates/host/src/youtube_music.js?raw'

/**
 * The scripts the host runs in the players' pages (crates/host/src), each as the host puts it in: the truck
 * speakers' script first, then the player's own, one script. One that doesn't compile does nothing at all (the
 * player never answers), so each is compiled here, never run.
 */
const AS_RUN: Record<string, string[]> = {
  YouTube: [cabSound, youtube],
  Bilibili: [cabSound, bilibili],
  'QQ Music': [cabSound, qqMusic],
  'Apple Music': [cabSound, appleMusic],
  'YouTube Music': [cabSound, youtubeMusic],
  Spotify: [cabSound, spotify],
  "Apple Music's sign-in": [appleMusicSignIn],
  // The web app's sites (Bilibili, QQ Music, NetEase Cloud Music): the truck speakers' script
  // first too (the site's sound through them, where the browser lets it), then the host's own.
  'Web app': [cabSound, webapp],
  Radio: [cabSound, radioHls, radio],
}

describe("the players' page scripts", () => {
  it('waits for the host before reporting QQ Music login and discards a previous account on switch', () => {
    const reports: unknown[] = []
    const webview = { postMessage: (m: unknown) => reports.push(m), addEventListener: () => {} }
    const page = { chrome: { webview } } as { chrome: { webview: typeof webview }; westplayRun(m: unknown): void }
    const load = new Function('window', 'localStorage', 'fetch', 'document', qqMusic)
    const check = async () => ({ ok: true, json: async () => ({ req: { code: 0 } }) })
    let saved = JSON.stringify({ cookie: 'old', cred: { musicid: 'previous' } })
    const storage = {
      getItem: () => saved,
      setItem: (_: string, value: string) => { saved = value },
    }
    load(page, storage, check, { cookie: '' })
    expect(reports).toEqual([{ ready: true }])
    page.westplayRun({ action: 'credential', cookies: 'current' })
    expect(JSON.parse(saved)).toEqual({ cookie: 'current', cred: null })
    expect(reports.at(-1)).toMatchObject({ signedIn: true })
    page.westplayRun({ action: 'credential', cookies: '' })
    expect(JSON.parse(saved)).toEqual({ cookie: '', cred: null })
    expect(reports.at(-1)).toMatchObject({ signedIn: false })
    page.westplayRun({ action: 'checkSession' })
    expect(reports).toHaveLength(4)
    expect(reports.at(-1)).toMatchObject({ signedIn: false })

    // A desktop logout while the WebView was closed removed the host file only.
    saved = JSON.stringify({ cookie: 'previous-session', cred: null })
    load(page, storage, check, { cookie: '' })
    page.westplayRun({ action: 'checkSession' })
    expect(reports.at(-1)).toMatchObject({ signedIn: false })
    expect(JSON.parse(saved).cookie).toBe('')

    saved = JSON.stringify({ cookie: '', cred: { musicid: 'page-only' } })
    load(page, storage, check, { cookie: '' })
    page.westplayRun({ action: 'checkSession' })
    expect(reports.at(-1)).toMatchObject({ signedIn: true })
  })

  it('checks the QQ Music session before playing and ignores stale replies and temporary errors', async () => {
    const states: boolean[] = []
    const webview = {
      postMessage: (m: { signedIn?: boolean }) => {
        if (typeof m.signedIn === 'boolean') states.push(m.signedIn)
      },
      addEventListener: () => {},
    }
    const page = { chrome: { webview } } as { chrome: { webview: typeof webview }; westplayRun(m: unknown): void }
    const calls: string[] = []
    const codes = [1000, 1000, 0, 10001]
    const request = async (_: string, init: RequestInit) => {
      calls.push(JSON.parse(String(init.body)).req.method)
      const code = codes.shift()
      if (code === undefined) throw new Error('offline')
      return { ok: true, json: async () => ({ req: { code } }) }
    }
    const storage = { getItem: () => null, setItem: () => {} }
    new Function('window', 'localStorage', 'fetch', 'document', qqMusic)(page, storage, request, { cookie: '' })
    const connect = (cookies: string) => page.westplayRun({ action: 'credential', cookies })
    const settle = () => new Promise((resolve) => setTimeout(resolve, 0))
    connect('expired')
    await settle()
    expect(calls).toEqual(['GetLoginUserInfo'])
    expect(states.at(-1)).toBe(false)
    states.length = 0
    connect('old')
    connect('new')
    await settle()
    expect(states).toEqual([true, true])
    connect('unrelated error')
    await settle()
    connect('offline')
    await settle()
    expect(states).not.toContain(false)
    expect(calls).toHaveLength(5)
  })

  it('keeps playable song ids and album details from both QQ Music search formats', async () => {
    let reply!: (message: unknown) => void
    const result = new Promise((resolve) => { reply = resolve })
    const webview = {
      postMessage: (m: { answer?: number }) => { if (m.answer === 1) reply(m) },
      addEventListener: () => {},
    }
    const page = { chrome: { webview } } as { chrome: { webview: typeof webview }; westplayRun(m: unknown): void }
    const list = [
      { songmid: 'first', songname: 'One', albummid: 'a', albumname: 'First' },
      { mid: 'second', name: 'Two', album: { mid: 'b', name: 'Second' } },
    ]
    const search = async () => ({ ok: true, json: async () => ({ data: { song: { list } } }) })
    new Function('window', 'localStorage', 'fetch', qqMusic)(page, { getItem: () => null }, search)
    page.westplayRun({ action: 'ask', id: 1, question: { ask: 'search', query: 'songs' } })
    expect(await result).toMatchObject({
      search: {
        songs: [
          { id: 'first', name: 'One', albumId: 'a', album: 'First' },
          { id: 'second', name: 'Two', albumId: 'b', album: 'Second' },
        ],
      },
    })
  })

  for (const [player, parts] of Object.entries(AS_RUN)) {
    it(`compile for ${player}`, () => {
      expect(() => new Function(parts.join('\n'))).not.toThrow()
    })
  }
})
