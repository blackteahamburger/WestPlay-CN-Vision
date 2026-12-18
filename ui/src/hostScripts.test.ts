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
    let saved = JSON.stringify({ cookie: 'old', cred: { musicid: 'previous' } })
    const storage = {
      getItem: () => saved,
      setItem: (_: string, value: string) => { saved = value },
    }
    new Function('window', 'localStorage', qqMusic)(page, storage)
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
    new Function('window', 'localStorage', qqMusic)(page, storage)
    page.westplayRun({ action: 'checkSession' })
    expect(reports.at(-1)).toMatchObject({ signedIn: false })
    expect(JSON.parse(saved).cookie).toBe('')

    saved = JSON.stringify({ cookie: '', cred: { musicid: 'page-only' } })
    new Function('window', 'localStorage', qqMusic)(page, storage)
    page.westplayRun({ action: 'checkSession' })
    expect(reports.at(-1)).toMatchObject({ signedIn: true })
  })

  for (const [player, parts] of Object.entries(AS_RUN)) {
    it(`compile for ${player}`, () => {
      expect(() => new Function(parts.join('\n'))).not.toThrow()
    })
  }
})
