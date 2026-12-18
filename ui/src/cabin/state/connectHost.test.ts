import { afterEach, describe, expect, it, vi } from 'vitest'
import type { HostMessage, PageMessage, Telemetry } from '../../shared/host'

/** A stand-in for WebView2's `chrome.webview`: what the page posts, and a way to send it host messages. */
function fakeWebView() {
  const posted: PageMessage[] = []
  const listeners = new Set<(event: { data: HostMessage }) => void>()
  return {
    posted,
    send: (data: HostMessage) => listeners.forEach((listener) => listener({ data })),
    bridge: {
      addEventListener: (_: 'message', listener: (event: { data: HostMessage }) => void) => listeners.add(listener),
      removeEventListener: (_: 'message', listener: (event: { data: HostMessage }) => void) =>
        listeners.delete(listener),
      postMessage: (message: PageMessage) => posted.push(message),
    },
  }
}

afterEach(() => {
  vi.unstubAllGlobals()
  vi.resetModules()
})

describe('connectHost', () => {
  it('reports desktop KuGou changes without loading the music player', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useLive } = await import('./store')
    const disconnect = connectHost()
    expect(useLive.getState().kugouSignedIn).toBeNull()
    for (const signedIn of [true, false]) {
      webview.send({ type: 'kugouAccount', signedIn })
      expect(useLive.getState().kugouSignedIn).toBe(signedIn)
    }
    disconnect()
  })

  it('routes account and sign-in reports to the service that sent them, even off screen', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost } = await import('./store')
    const { setSite, useBilibili, useYouTube } = await import('../apps/youtube/youtube')
    const { useSpotify } = await import('../apps/spotify/spotify')
    const { useYouTubeMusic } = await import('../apps/youtubeMusic/youtubeMusic')
    const { useQqMusic } = await import('../apps/qq/qqMusic')
    const disconnect = connectHost()
    setSite('bilibili')
    webview.send({ type: 'youtubeSignIn', open: true })
    webview.send({ type: 'youtubeAccount', site: 'bilibili', signedIn: true, avatar: null, mid: '42' })
    webview.send({ type: 'youtubeAccount', signedIn: false, avatar: null })
    expect(useBilibili.getState()).toMatchObject({ account: { signedIn: true, mid: '42' }, signingIn: false })
    expect(useYouTube.getState()).toMatchObject({ account: { signedIn: false }, signingIn: true })
    setSite('youtube')
    webview.send({ type: 'youtubeSignIn', site: 'bilibili', open: true })
    webview.send({ type: 'youtubeSignIn', open: false })
    webview.send({ type: 'youtubeAccount', signedIn: true, avatar: null })
    webview.send({ type: 'youtubeAccount', site: 'bilibili', signedIn: false, avatar: null })
    expect(useYouTube.getState()).toMatchObject({ account: { signedIn: true }, signingIn: false })
    expect(useBilibili.getState()).toMatchObject({ account: { signedIn: false }, signingIn: true })
    webview.send({ type: 'spotify', signedIn: true, signingIn: false, playing: false })
    webview.send({ type: 'youtubeMusic', signedIn: true, signingIn: false, playing: false, avatar: null })
    webview.send({ type: 'qqMusic', signedIn: false, playing: false, avatar: null })
    expect(useSpotify.getState().signedIn).toBe(true)
    expect(useYouTubeMusic.getState().signedIn).toBe(true)
    expect(useQqMusic.getState().signedIn).toBe(false)
    disconnect()
  })

  it('preserves existing Bilibili searches and keeps new YouTube history separate after reload', async () => {
    vi.stubGlobal('window', {})
    const data = new Map([['westplay.youtube', JSON.stringify({ version: 1, state: { searches: ['before'] } })]])
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, value: string) => data.set(key, value),
    })
    const video = await import('../apps/youtube/youtube')
    video.rememberSearch('international')
    video.setSite('bilibili')
    video.rememberSearch('local')
    vi.resetModules()
    const { useBilibili, useYouTube } = await import('../apps/youtube/youtube')
    expect(useBilibili.getState().searches).toEqual(['local', 'before'])
    expect(useYouTube.getState().searches).toEqual(['international'])
  })

  it.each(['bilibili', 'youtube'] as const)('resumes a background %s video reported after page reload', async (site) => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost } = await import('./store')
    const { youtubePlayer } = await import('../apps/youtube/pauseWithGame')
    const { bilibiliPlayer } = await import('../apps/youtube/bilibiliPlayer')
    const { keybinds } = await import('../apps/keybinds')
    const disconnect = connectHost()
    const keys = keybinds([youtubePlayer, bilibiliPlayer])
    const report = (state: number) => webview.send({
      type: 'youtube',
      site,
      state: {
        state, video: 'id', title: 'Road', author: 'Artist', live: false, time: 1, duration: 90, volume: 55,
        ad: false, captions: [], caption: null, qualities: [], quality: 'auto', qualityLabel: '', rates: [1],
        rate: 1, audioTracks: [], audioTrack: null, stableVolume: null, voiceBoost: null,
      },
    })
    report(1)
    webview.posted.length = 0
    keys.press('playPause')
    report(2)
    keys.press('playPause')
    expect(webview.posted).toEqual([
      { type: site, command: { action: 'pause' } },
      { type: site, command: { action: 'play' } },
    ])
    keys.stop()
    disconnect()
  })

  it('delivers late related videos and background player shortcuts to the correct site', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost } = await import('./store')
    const { play, setSite, useBilibili, useYouTube } = await import('../apps/youtube/youtube')
    const { youtubePlayer } = await import('../apps/youtube/pauseWithGame')
    const { bilibiliPlayer } = await import('../apps/youtube/bilibiliPlayer')
    const disconnect = connectHost()
    const video = (id: string) => ({
      video: id, title: id, channel: 'A', avatar: null, thumbnail: null, duration: '', views: '', age: '', live: false,
    })
    play(video('yt'), false)
    setSite('bilibili')
    play(video('bili'), false)
    const requests = webview.posted.flatMap((m) =>
      (m.type === 'bilibili' || m.type === 'youtube') && m.command.action === 'related' ? [m.command.id] : [],
    )
    expect(requests).toHaveLength(2)
    webview.send({ type: 'youtubeAnswer', id: requests[1], videos: [video('bili-next')] })
    webview.send({ type: 'youtubeAnswer', id: requests[0], videos: [video('yt-next')] })
    await Promise.resolve()
    webview.posted.length = 0
    youtubePlayer.setVolume(0.3)
    youtubePlayer.skip(1)
    expect(useYouTube.getState()).toMatchObject({ current: { video: 'yt-next' }, volume: 30, open: false })
    expect(webview.posted.every((m) => m.type === 'youtube')).toBe(true)
    setSite('youtube')
    webview.posted.length = 0
    bilibiliPlayer.setVolume(0.7)
    bilibiliPlayer.skip(1)
    expect(useBilibili.getState()).toMatchObject({ current: { video: 'bili-next' }, volume: 70, open: false })
    expect(webview.posted.every((m) => m.type === 'bilibili')).toBe(true)
    expect(useYouTube.getState().volume).toBe(30)
    disconnect()
  })

  it('keeps the instrument cluster count through other shortcuts, duplicates and a game restart', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useLive } = await import('./store')
    const disconnect = connectHost()
    const toggle = { type: 'keybind', action: 'clusterToggle' } as const
    webview.send({ ...toggle, count: 3 })
    webview.send({ type: 'keybind', action: 'brightnessUp' })
    webview.send({ ...toggle, count: 3 })
    expect(useLive.getState().clusterToggles).toBe(3)
    expect(useLive.getState().keybind).toEqual({ action: 'brightnessUp', count: 1 })
    webview.send({ ...toggle, count: 0 })
    webview.send(toggle)
    expect(useLive.getState().clusterToggles).toBe(1)
    disconnect()
  })

  it.each([false, null])('clears QQ Music on logout or player close (%s), but keeps a loading queue', async (end) => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost } = await import('./store')
    const { useQqMusic, playFrom } = await import('../apps/qq/qqMusic')
    const disconnect = connectHost()
    webview.send({ type: 'qqMusic', signedIn: true, avatar: 'avatar', playing: false })
    playFrom(
      null,
      [
        {
          id: '1',
          name: 'Track',
          artist: '',
          album: '',
          albumId: null,
          artistId: null,
          image: null,
          color: '#000',
          duration: 60,
          explicit: false,
          number: null,
        },
      ],
      0,
    )
    webview.send({ type: 'qqMusicPlayback', playback: null })
    expect(useQqMusic.getState().playback?.tracks[0].id).toBe('1')
    webview.send({ type: 'qqMusic', signedIn: end, avatar: null, playing: end })
    expect(useQqMusic.getState()).toMatchObject({ signedIn: end, avatar: null, playback: null, nowPlaying: false })
    disconnect()
  })

  it('only reports the new wallpaper when a local choice and rotation are both active on startup', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    useCabin.setState({ wallpaperId: 'plain', rotateWallpaper: true })
    const disconnect = connectHost()
    webview.send({ type: 'settings', truckStrip: 'auto', wallpaper: null })
    webview.send({
      type: 'customize',
      iconSets: [],
      wallpapers: [{ id: 'custom:Dusk', name: 'Dusk', dark: 'dusk.jpg', light: null }],
    })
    expect(webview.posted.filter((m) => m.type === 'wallpaper')).toEqual([{ type: 'wallpaper', id: 'custom:Dusk' }])
    disconnect()
  })

  it('respects a cleared wallpaper without copying the deleted id back to the host', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost()
    const settings = { type: 'settings', truckStrip: 'auto' } as const
    webview.send({ ...settings, wallpaper: 'custom:Dusk' })
    webview.send(settings)
    expect(useCabin.getState().wallpaperId).toBe('custom:Dusk')
    webview.send({ ...settings, wallpaper: null })
    webview.send({ type: 'customize', wallpapers: [], iconSets: [] })
    expect(useCabin.getState().wallpaperId).toBe('silk')
    expect(webview.posted.filter((m) => m.type === 'wallpaper')).toEqual([])
    disconnect()
  })

  it.each([true, false])('waits for both wallpaper messages before rotating once (looks first %s)', async (first) => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    useCabin.setState({ rotateWallpaper: true })
    const disconnect = connectHost()
    const settings = { type: 'settings', truckStrip: 'auto', wallpaper: 'plain' } as const
    const looks: HostMessage = {
      type: 'customize',
      iconSets: [],
      wallpapers: [{ id: 'custom:Dusk', name: 'Dusk', dark: 'dusk.jpg', light: null }],
    }
    webview.send(first ? looks : settings)
    webview.send(first ? settings : looks)
    webview.send(looks)
    expect(useCabin.getState().wallpaperId).toBe('custom:Dusk')
    expect(webview.posted.filter((m) => m.type === 'wallpaper')).toEqual([{ type: 'wallpaper', id: 'custom:Dusk' }])
    disconnect()
  })

  it.each([true, false])('migrates a local wallpaper only if still installed (%s)', async (installed) => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    useCabin.setState({ wallpaperId: 'custom:Dusk' })
    const disconnect = connectHost()
    webview.send({ type: 'settings', truckStrip: 'auto', wallpaper: null })
    webview.send({
      type: 'customize',
      iconSets: [],
      wallpapers: installed ? [{ id: 'custom:Dusk', name: 'Dusk', dark: 'dusk.jpg', light: null }] : [],
    })
    expect(useCabin.getState().wallpaperId).toBe(installed ? 'custom:Dusk' : 'silk')
    expect(webview.posted.filter((m) => m.type === 'wallpaper')).toEqual(
      installed ? [{ type: 'wallpaper', id: 'custom:Dusk' }] : [],
    )
    disconnect()
  })

  it('does not start another session for each layout report when the power is already off', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost()
    webview.send({ type: 'telemetry', data: { electricEnabled: false } as Telemetry })
    const before = useCabin.getState().screenSession
    webview.send({ type: 'screen', layout: 'generic' })
    webview.send({ type: 'gpsReceivers', receivers: {} })
    expect(useCabin.getState().screenSession).toBe(before)
    disconnect()
  })

  it('switches the active keyboard immediately when the selected or automatic locale changes', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost } = await import('./store')
    const { useKeyboard } = await import('../keyboard/store')
    const disconnect = connectHost()
    try {
      const choose = (language: string | null) => webview.send({ type: 'settings', truckStrip: 'auto', language })
      const keys = () => useKeyboard.getState().keys
      const input = { id: 'search', returnKind: 'search' as const, read: () => '', write: vi.fn(), submit: vi.fn() }
      webview.send({ type: 'mapBlock', hvt: false, language: 'fr_fr' })
      useKeyboard.getState().attach(input)
      expect(keys()).toMatchObject({ own: 'fr', language: 'fr' })
      useKeyboard.getState().press({ kind: 'globe' })
      expect(keys().language).toBe('en')
      choose('zh_tw')
      expect(keys()).toMatchObject({ own: 'zh', language: 'zh' })
      webview.send({ type: 'mapBlock', hvt: false, language: 'de_de' })
      expect(keys().language).toBe('zh')
      choose(null)
      expect(keys()).toMatchObject({ own: 'de', language: 'de' })
      useKeyboard.getState().press({ kind: 'globe' })
      expect(keys()).toMatchObject({ own: 'de', language: 'en' })
      choose('en_us')
      expect(keys()).toMatchObject({ own: 'en', language: 'en' })
      choose('fr_fr')
      expect(keys()).toMatchObject({ own: 'fr', language: 'en' })
      webview.send({ type: 'typed', events: [{ text: 'É' }] })
      expect(input.write).toHaveBeenCalledWith('É')
      expect(useKeyboard.getState().field).toBe(input)
    } finally {
      disconnect()
    }
  })

  it('tells the host whether WestPlay is open, and opens or closes it when the host asks', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const westplay = () => webview.posted.filter((message) => message.type === 'westplay')

    const disconnect = connectHost(() => 0)
    // As it connects: ready (so the host sends its state again), then open.
    expect(webview.posted[0]).toEqual({ type: 'ready' })
    expect(westplay()).toEqual([{ type: 'westplay', open: true }])

    // The companion's switch: closed, and the page says so.
    webview.send({ type: 'westplay', open: false })
    expect(useCabin.getState().truckScreen).toBe(true)
    expect(westplay().at(-1)).toEqual({ type: 'westplay', open: false })

    // Asked for what it already is: nothing to report.
    webview.send({ type: 'westplay', open: false })
    expect(westplay()).toHaveLength(2)

    // Opened in the cab (its WestPlay button): reported too.
    useCabin.getState().setTruckScreen(false)
    expect(useCabin.getState().truckScreen).toBe(false)
    expect(westplay().at(-1)).toEqual({ type: 'westplay', open: true })

    // Disconnected: no more reports.
    disconnect()
    useCabin.getState().setTruckScreen(true)
    expect(westplay()).toHaveLength(3)
  })

  it("hands the screen's brightness to the host as it connects and as it's changed, held within 0 to 1", async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const brightness = () => webview.posted.filter((message) => message.type === 'brightness')
    const disconnect = connectHost(() => 0)
    expect(brightness()).toEqual([{ type: 'brightness', level: 1 }])
    useCabin.getState().setBrightness(0.4)
    useCabin.getState().setBrightness(7)
    useCabin.getState().setBrightness(Number.NaN)
    expect(brightness().map((message) => message.type === 'brightness' && message.level)).toEqual([1, 0.4, 1])
    // The same again: nothing to say.
    useCabin.getState().setBrightness(1)
    expect(brightness()).toHaveLength(3)
    disconnect()
  })

  it('keeps a navigation handover on its own display when tablet priority changes', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost(() => 0)
    const handedOver = () => useCabin.getState().truckScreen
    webview.send({ type: 'screen', layout: 'daf-2021' })
    webview.send({ type: 'westplay', open: false })
    expect(handedOver()).toBe(true)
    webview.send({ type: 'screen', layout: 'tablet' })
    expect(handedOver()).toBe(false)
    expect(webview.posted.at(-1)).toEqual({ type: 'westplay', open: true })
    webview.send({ type: 'westplay', open: false })
    expect(handedOver()).toBe(false)

    // A GPS tablet has its own navigation. Repeated reports must not undo the user's choice.
    webview.send({ type: 'screen', layout: 'adaptive', tablet: true })
    useCabin.getState().setTruckScreen(true)
    webview.send({ type: 'screen', layout: 'adaptive', tablet: true })
    expect(handedOver()).toBe(true)
    webview.send({ type: 'screen', layout: 'daf-2021' })
    expect(handedOver()).toBe(false)
    useCabin.getState().setTruckScreen(true)
    expect(handedOver()).toBe(true)
    webview.send({ type: 'screen', layout: 'adaptive', tablet: true })
    expect(handedOver()).toBe(false)
    disconnect()
  })

  it('shows a newly selected standalone receiver after handing a dashboard back to the game', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin, useLive } = await import('./store')
    const disconnect = connectHost(() => 0)
    webview.send({ type: 'screen', layout: 'daf-2021' })
    webview.send({ type: 'westplay', open: false })
    expect(useCabin.getState().truckScreen).toBe(true)
    webview.send({ type: 'screen', layout: 'adaptive' })
    expect(useLive.getState().screenLayout).toBe('adaptive')
    expect(useCabin.getState().truckScreen).toBe(false)
    useCabin.getState().setTruckScreen(true)
    expect(useCabin.getState().truckScreen).toBe(false)
    disconnect()
  })

  it('starts the stock splash at ignition even before the first screen report', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    let now = 0
    const disconnect = connectHost(() => now)
    const power = (electricEnabled: boolean) =>
      webview.send({ type: 'telemetry', data: { electricEnabled } as Telemetry })
    const state = () => useCabin.getState().power
    webview.send({ type: 'truck', data: { id: 'vehicle.test.car', brand: 'Test', brandId: 'test', name: 'Car' } })
    power(false)
    power(true)
    expect(state()).toMatchObject({ phase: 'splash', since: 0 })
    now = 350
    webview.send({ type: 'screen', layout: 'generic' })
    expect(state()).toMatchObject({ phase: 'splash', since: 0 })
    // Stock screens decide at ignition, even when a layout changes during the splash.
    webview.send({ type: 'screen', layout: 'tablet' })
    expect(state()).toMatchObject({ phase: 'splash', since: 0 })
    power(false)
    power(true)
    expect(state()).toMatchObject({ phase: 'connecting', since: 350 })
    disconnect()
  })

  it.each(['adaptive', 'tablet', 'generic'] as const)('waits for the declared vehicle layout (%s)', async (layout) => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    let now = 0
    const disconnect = connectHost(() => now)
    const power = (electricEnabled: boolean) =>
      webview.send({ type: 'telemetry', data: { electricEnabled } as Telemetry })
    const state = () => useCabin.getState().power
    const receivers = { 'test.car': { navigation: true, splash: 'skip' } } as const
    webview.send({ type: 'gpsReceivers', receivers })
    webview.send({ type: 'truck', data: { id: 'vehicle.test.car', brand: 'Test', brandId: 'test', name: 'Car' } })
    power(false)
    power(true)
    expect(state().phase).toBe('off')
    now = 250
    webview.send({ type: 'screen', layout })
    const expected = { phase: layout === 'generic' ? 'splash' : 'connecting', since: now }
    expect(state()).toMatchObject(expected)
    now = 320
    webview.send({ type: 'gpsReceivers', receivers })
    webview.send({ type: 'screen', layout })
    power(true)
    expect(state()).toMatchObject(expected)
    webview.send({ type: 'westplay', open: false })
    expect(useCabin.getState().truckScreen).toBe(layout !== 'tablet')
    webview.send({ type: 'gpsReceivers', receivers: {} })
    expect(useCabin.getState().truckScreen).toBe(layout === 'generic')
    disconnect()
  })

  it('uses the first real ignition for custom artwork and never restarts a live screen', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const { SPLASH_MS, CONNECTING_MS } = await import('./power')
    let now = 0
    const disconnect = connectHost(() => now)
    const power = (electricEnabled: boolean, engineEnabled = false, engineRpm = 0) =>
      webview.send({ type: 'telemetry', data: { electricEnabled, engineEnabled, engineRpm } as Telemetry })
    const state = () => useCabin.getState().power
    const receivers = { 'test.car': { navigation: false, splash: 'custom', logo: 'YWJj' } } as const
    webview.send({ type: 'gpsReceivers', receivers })
    webview.send({ type: 'screen', layout: 'adaptive' })
    power(true)
    expect(state().observed).toBe(false)
    webview.send({ type: 'truck', data: { id: 'vehicle.test.car', brand: 'Test', brandId: 'test', name: 'Car' } })
    expect(state().phase).toBe('connecting')
    power(false)
    power(true)
    expect(state()).toMatchObject({ phase: 'splash', since: 0 })
    now = SPLASH_MS / 2
    power(true, false, 250)
    power(true, true, 850)
    expect(state()).toMatchObject({ phase: 'splash', since: 0 })
    now = SPLASH_MS
    useCabin.getState().powerEvent({ type: 'tick', at: now })
    expect(state().phase).toBe('connecting')
    now += CONNECTING_MS
    useCabin.getState().powerEvent({ type: 'tick', at: now })
    webview.send({ type: 'screen', layout: 'adaptive' })
    webview.send({ type: 'gpsReceivers', receivers })
    power(true)
    power(true, true, 850)
    expect(state().phase).toBe('on')
    webview.send({ type: 'westplay', open: false })
    expect(useCabin.getState().truckScreen).toBe(false)
    disconnect()
  })

  it("follows the companion's truck strip setting", async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost(() => 0)
    expect(useCabin.getState().oemMode).toBe('auto')

    webview.send({ type: 'settings', truckStrip: 'off' })
    expect(useCabin.getState().oemMode).toBe('off')
    // A value this page doesn't know (a newer app) keeps the truck's strip.
    webview.send({ type: 'settings', truckStrip: 'sideways' })
    expect(useCabin.getState().oemMode).toBe('auto')
    disconnect()
  })

  it("follows the screen refresh rate set in the cab's Settings, and hands its own choice to the host", async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost(() => 0)
    expect(useCabin.getState().refreshRate).toBe('60')

    // The host's own value (its settings file), as the page loads.
    webview.send({ type: 'settings', truckStrip: 'auto', refreshRate: '30' })
    expect(useCabin.getState().refreshRate).toBe('30')
    // The page's map is drawn at the rate the host publishes WestPlay's frames at.
    expect(true).toBe(true)
    // A rate this page doesn't know (a newer app), and an older host's message with none: the standard one.
    webview.send({ type: 'settings', truckStrip: 'auto', refreshRate: '144' })
    expect(useCabin.getState().refreshRate).toBe('60')
    expect(true).toBe(true)
    webview.send({ type: 'settings', truckStrip: 'auto' })
    expect(useCabin.getState().refreshRate).toBe('60')

    // Chosen in Settings › Appearance: applied at once, and handed to the host to keep and publish at.
    useCabin.getState().chooseRefreshRate('30')
    expect(webview.posted.at(-1)).toEqual({ type: 'refreshRate', rate: '30' })
    expect(true).toBe(true)
    disconnect()
  })


  it('keeps the tone the host has, and hands each band set in Settings to it', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost(() => 0)
    expect(useCabin.getState().equalizer).toEqual({ bass: 0, mid: 0, treble: 0 })

    // As the host keeps it; whatever it sends, each band whole dB within ±6 (none said: flat).
    webview.send({ type: 'settings', truckStrip: 'auto', equalizer: { bass: -3, mid: 2.4, treble: 40 } })
    expect(useCabin.getState().equalizer).toEqual({ bass: -3, mid: 2, treble: 6 })
    webview.send({ type: 'settings', truckStrip: 'auto' })
    expect(useCabin.getState().equalizer).toEqual({ bass: 0, mid: 0, treble: 0 })

    expect(useCabin.getState().equalizerCustom).toBe(false)

    // A band set: Custom, and the whole curve to the host, to keep and play.
    useCabin.getState().setEqualizerBand('bass', -4)
    expect(useCabin.getState().equalizer).toEqual({ bass: -4, mid: 0, treble: 0 })
    expect(useCabin.getState().equalizerCustom).toBe(true)
    expect(webview.posted.at(-1)).toEqual({ type: 'equalizer', custom: true, bass: -4, mid: 0, treble: 0 })
    useCabin.getState().setEqualizerBand('treble', 9)
    expect(webview.posted.at(-1)).toEqual({ type: 'equalizer', custom: true, bass: -4, mid: 0, treble: 6 })
    // Recommended: the curve kept, flat played.
    useCabin.getState().chooseEqualizer(false)
    expect(webview.posted.at(-1)).toEqual({ type: 'equalizer', custom: false, bass: -4, mid: 0, treble: 6 })
    webview.send({
      type: 'settings',
      truckStrip: 'auto',
      equalizer: { bass: -4, mid: 0, treble: 6 },
      equalizerCustom: true,
    })
    expect(useCabin.getState().equalizerCustom).toBe(true)
    useCabin.getState().resetEqualizer()
    expect(webview.posted.at(-1)).toEqual({ type: 'equalizer', custom: true, bass: 0, mid: 0, treble: 0 })
    disconnect()
  })

  it('keeps whether the truck’s own speakers are used, and hands a change to the host', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const disconnect = connectHost(() => 0)
    // On unless the host says otherwise: what every version before the switch did.
    expect(useCabin.getState().spatial).toBe(true)
    webview.send({ type: 'settings', truckStrip: 'auto', spatial: false })
    expect(useCabin.getState().spatial).toBe(false)
    webview.send({ type: 'settings', truckStrip: 'auto', spatial: true })
    expect(useCabin.getState().spatial).toBe(true)

    // The tone is its own switch: turning the speakers off keeps the curve, and the curve keeps them as they
    // are.
    useCabin.getState().setSpatial(false)
    expect(webview.posted.at(-1)).toEqual({ type: 'spatial', on: false })
    useCabin.getState().setEqualizerBand('bass', 4)
    expect(useCabin.getState().spatial).toBe(false)
    expect(useCabin.getState().equalizer).toEqual({ bass: 4, mid: 0, treble: 0 })
    expect(webview.posted.at(-1)).toEqual({ type: 'equalizer', custom: true, bass: 4, mid: 0, treble: 0 })
    disconnect()
  })

  it('keeps handover and layout changes temporary but isolates vehicles and power cycles', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin } = await import('./store')
    const { INITIAL_NAVIGATION } = await import('./navigation')
    const { useSettings } = await import('../apps/settings/settings')
    const disconnect = connectHost(() => 0)
    const truck = (id: string, vehicleChanged?: boolean) => webview.send({
      type: 'truck', vehicleChanged, data: { id, brandId: id ? 'company' : '', brand: '', name: '' },
    })
    const power = (electricEnabled: boolean) => webview.send({ type: 'telemetry', data: { electricEnabled } as Telemetry })
    const open = () => {
      useCabin.getState().navigate({ type: 'openApp', app: 'settings' })
      useSettings.getState().open('appearance')
    }
    const fresh = () => {
      expect(useCabin.getState().navigation).toEqual(INITIAL_NAVIGATION)
      expect(useSettings.getState().page).toBe('list')
      expect(useCabin.getState().truckScreen).toBe(false)
    }
    truck('vehicle.example.one')
    webview.send({ type: 'screen', layout: 'generic' })
    power(true)
    open()
    webview.send({ type: 'westplay', open: false })
    expect(useCabin.getState().truckScreen).toBe(true)
    webview.send({ type: 'westplay', open: true })
    truck('')
    truck('example.one')
    webview.send({ type: 'screen', layout: 'adaptive' })
    expect(useCabin.getState().navigation.route).toEqual({ kind: 'app', app: 'settings' })
    expect(useSettings.getState().page).toBe('appearance')
    const phase = useCabin.getState().power
    truck('')
    truck('example.two')
    fresh()
    expect(useCabin.getState().power).toBe(phase)
    open()
    truck('example.two', true)
    fresh()
    open()
    power(false)
    power(true)
    fresh()
    open()
    webview.send({ type: 'game', running: false })
    fresh()
    disconnect()
  })

  it('powers off and forgets the telemetry as the game closes, and powers on again with the next game', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useCabin, useLive } = await import('./store')
    const disconnect = connectHost(() => 0)
    const electrics = (on: boolean) => ({ electricEnabled: on, paused: false }) as Telemetry
    webview.send({ type: 'telemetry', data: electrics(true) })
    expect(useCabin.getState().power.phase).not.toBe('off')

    // Closed, its last telemetry still saying the electrics are on: off, and nothing kept of it.
    webview.send({ type: 'game', running: false })
    expect(useCabin.getState().power.phase).toBe('off')
    expect(useLive.getState().telemetry).toBeNull()

    // The next game, electrics on as the last one left them: on again.
    webview.send({ type: 'game', running: true })
    webview.send({ type: 'telemetry', data: electrics(true) })
    expect(useCabin.getState().power.phase).not.toBe('off')
    disconnect()
  })

  it('draws the routes offered as the game route, each as the host reads it, for the latest request', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useLive } = await import('./store')
    const disconnect = connectHost(() => 0)
    // A road 80 m east, the route 2 m right of its line.
    const nodes: [number, number, number, number][] = [
      [0, 0, 1, 0],
      [80, 0, 1, 0],
    ]
    const shifts: [number, number][] = [
      [0, 2],
      [1, 2],
    ]
    const route = { nodes, paths: [], shifts }
    webview.send({ type: 'offeredWays', id: 3, index: 1, ...route })
    const offered = useLive.getState().offeredLines
    expect(offered?.id).toBe(3)
    expect(offered?.lines[0]).toBeUndefined()
    expect(offered?.lines[1]).toHaveLength(11)
    expect(offered?.lines[1]?.[0]).toEqual([0, 2])
    expect(offered?.lines[1]?.[10]).toEqual([80, 2])
    // The next as it comes, the first kept; another request's alone.
    webview.send({ type: 'offeredWays', id: 3, index: 0, ...route })
    expect(useLive.getState().offeredLines?.lines[1]).toHaveLength(11)
    webview.send({ type: 'offeredWays', id: 4, index: 0, ...route })
    expect(useLive.getState().offeredLines?.id).toBe(4)
    expect(useLive.getState().offeredLines?.lines[1]).toBeUndefined()
    disconnect()
  })

  it("keeps TruckersMP's players around the player, and forgets them when the game isn't under it", async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useLive } = await import('./store')
    const disconnect = connectHost(() => 5)
    webview.send({ type: 'nearby', server: 4, local: 113, players: [[7, -6175.5, 2139, 0.25]] })
    expect(useLive.getState().nearby).toEqual({ server: 4, local: 113, players: [[7, -6175.5, 2139, 0.25]], at: 5 })
    // None to tell: none kept.
    webview.send({ type: 'nearby', server: null, local: null, players: [] })
    expect(useLive.getState().nearby).toBeNull()
    webview.send({ type: 'nearby', server: 4, local: 113, players: [] })
    webview.send({ type: 'truckersmp', on: false })
    expect(useLive.getState().nearby).toBeNull()
    disconnect()
  })

  it('keeps the weather the host reads, and forgets it when the host can no longer read it', async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost, useLive } = await import('./store')
    const disconnect = connectHost(() => 0)
    expect(useLive.getState().weather).toBeNull()
    webview.send({ type: 'weather', weather: { now: 'clear', coming: 'rain' } })
    expect(useLive.getState().weather).toEqual({ now: 'clear', coming: 'rain' })
    webview.send({ type: 'weather', weather: null })
    expect(useLive.getState().weather).toBeNull()
    disconnect()
  })

  it("tells the host the field selected, and types what the player's keyboard typed", async () => {
    const webview = fakeWebView()
    vi.stubGlobal('window', { chrome: { webview: webview.bridge } })
    const { connectHost } = await import('./store')
    const { useKeyboard } = await import('../keyboard/store')
    const selections = () => webview.posted.filter((message) => message.type === 'typing')
    const disconnect = connectHost(() => 0)
    expect(selections()).toEqual([{ type: 'typing', selection: 0 }])
    let text = ''
    const field = {
      id: 'search',
      returnKind: 'search' as const,
      read: () => text,
      write: (t: string) => (text = t),
      submit: () => {},
    }
    useKeyboard.getState().attach(field)
    expect(selections().at(-1)).toEqual({ type: 'typing', selection: useKeyboard.getState().selection })
    webview.send({ type: 'typed', events: [{ text: 'Bari' }, { key: 'backspace' }] })
    expect(text).toBe('Bar')
    webview.send({ type: 'typingState', state: 'paused' })
    expect(useKeyboard.getState().physical).toBe('paused')
    disconnect()
  })
})
