import { startTransition, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useAppIcon, useLook } from '../state/hooks'
import { MapView } from '../dashboard/MapView'
import { type AppId, APPS } from '../state/apps'
import { useLaunchStyle, whenTransitionEnds } from '../state/launch'
import { CalendarApp } from './calendar/CalendarApp'
import { useLanguage, useText } from '../state/text'
import { isCopied, noteOpened, openedBefore, saveCopy, savedCopy } from './launchCopies'
import { MusicApp } from './music/MusicApp'
import { KugouApp } from './kugou/KugouApp'
import { KuwoApp } from './kuwo/KuwoApp'
import { NeteaseApp } from './netease/NeteaseApp'
import { QqApp } from './qq/QqApp'
import { PlayerApp } from './player/PlayerApp'
import { RadioApp } from './radio/RadioApp'
import { SafariApp } from './safari/SafariApp'
import { SettingsApp } from './settings/SettingsApp'
import { WebApp } from './web/WebAppScreen'
import { SpotifyApp } from './spotify/SpotifyApp'
import { YouTubeMusicApp } from './youtubeMusic/YouTubeMusicApp'
import { YouTubeApp } from './youtube/YouTubeApp'
import { setDark, setSite, useVideoSite, type VideoSite } from './youtube/youtube'
import { VehicleApp } from './vehicle/VehicleApp'
import { TimetableApp } from './timetable/TimetableApp'
import { WeatherApp } from './weather/WeatherApp'
import './apps.css'

/**
 * An open app: its window, which grows out of the icon that opened it and shrinks back into its Home icon
 * (state/launch.ts). Like CarPlay's, app windows are opaque: the wallpaper belongs to Home and the
 * Dashboard. Each app replaces its placeholder as it is built (M4-M6).
 *
 * A heavy app the player opens for the first time since the page loaded (apps/launchCopies.ts) first shows
 * its saved launch copy, static: the window
 * grows out of the icon with that, nothing to build in the frame it starts. Once the window has opened, the
 * real app is built (in slices) and takes the copy's place; its first frame, as the player sees it (signed
 * in or not, their language and appearance), is saved as the copy for the next opening.
 */
export function AppScreen({ app }: { app: AppId }) {
  const launch = useLaunchStyle(app, { kind: 'window' })
  const language = useLanguage()
  // Its first opening since the page loaded: the cold one, through the copy.
  const [first] = useState(() => isCopied(app) && !openedBefore(app))
  const [copy] = useState(() => (first ? savedCopy(app, language) : null))
  const [live, setLive] = useState(copy === null)
  // The real app's first frame at a first opening (cold: its own loading looks, signed in or not), saved as
  // the next first opening's copy, before it's drawn: what's saved is what replaces the copy. (A copy built
  // apart showed the signed-out app; one saved at a later opening held its content: owner 2026-10-21.)
  const appWindow = useRef<HTMLDivElement>(null)
  const saved = useRef(false)
  useLayoutEffect(() => {
    if (!live || saved.current || !first) return
    saved.current = true
    noteOpened(app)
    const markup = appWindow.current?.innerHTML
    if (markup) saveCopy(app, language, markup)
  }, [live, first, app, language])
  useEffect(() => {
    if (live) return
    let gone = false
    whenTransitionEnds(() => {
      if (!gone) startTransition(() => setLive(true))
    })
    return () => {
      gone = true
    }
  }, [live])
  if (!live && copy !== null) {
    // The copy: markup this page saved from its own app, shown as it was (no script in it).
    return (
      <div ref={appWindow} className="screen app-window" style={launch} dangerouslySetInnerHTML={{ __html: copy }} />
    )
  }
  return (
    <div ref={appWindow} className="screen app-window" style={launch}>
      <AppContent app={app} />
    </div>
  )
}

function AppContent({ app }: { app: AppId }) {
  const text = useText()
  switch (app) {
    case 'maps':
      return (
        <section className="app-panel maps-app" aria-label={text.apps.maps}>
          <MapView interactive />
        </section>
      )
    // Apple Music's own player, as WestPlay shipped it (westplay_host::apple_music).
    case 'music':
      return <MusicApp />
    case 'netease':
      return <NeteaseApp />
    case 'bilibili':
    case 'youtube':
      return <VideoApp site={app} />
    case 'qqMusic':
      return <QqApp />
    case 'spotify':
      return <SpotifyApp />
    case 'youtubeMusic':
      return <YouTubeMusicApp />
    case 'douyin':
      return <WebApp site="douyin" />
    case 'kugou':
      // KuGou Music, drawn by the page itself (`apps/kugou`): NetEase's own pattern — a self-drawn app over
      // the local layer (the same layer's kugou routes), its player this page's own `Audio`, its words NetEase's
      // words page. It stood as the site in the host's WebView before.
      return <KugouApp />
    case 'kuwo':
      // Kuwo Music, drawn by the page itself (apps/kuwo): the same pattern as KuGou's — the local layer's
      // kuwo routes, this page's own Audio, NetEase's words page.
      return <KuwoApp />
    // The truck's own condition, from the game's telemetry.
    case 'vehicle':
      return <VehicleApp />
    // The passenger timetable: the coach's remaining calls, on a passenger job only.
    case 'timetable':
      return <TimetableApp />
    case 'settings':
      return <SettingsApp />
    case 'weather':
      return <WeatherApp />
    case 'calendar':
      return <CalendarApp />
    case 'player':
      return <PlayerApp />
    case 'radio':
      return <RadioApp />
    case 'safari':
      return <SafariApp />
    default:
      return <NotBuiltYet app={app} />
  }
}

// Select the correct player before mounting its shelves and issuing any requests.
function VideoApp({ site }: { site: VideoSite }) {
  const { appearance } = useLook()
  const active = useVideoSite()
  useLayoutEffect(() => {
    setSite(site)
    if (site === 'bilibili') setDark(appearance === 'dark')
  }, [site, appearance])
  return active === site ? <YouTubeApp key={site} /> : null
}

/**
 * An app not built yet (Phone, Messages: owner 2026-11-03, "this app is not ready yet"): its icon, its name and
 * that it isn't ready. Deliberately plain.
 */
function NotBuiltYet({ app }: { app: AppId }) {
  const text = useText()
  const icon = useAppIcon(APPS[app].icon)
  return (
    <section className="app-panel not-built" aria-label={text.apps[app]}>
      <img src={icon} alt="" />
      <div className="name">{text.apps[app]}</div>
      <div className="note">{text.notBuiltYet}</div>
    </section>
  )
}
