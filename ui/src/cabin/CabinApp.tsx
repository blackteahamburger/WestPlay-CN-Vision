import { PluginScreen, usePlugins } from './plugins/runtime'
import { providePluginPlayers } from './plugins/media'
import { useEffect, useState } from 'react'
import { isInHost, postToHost } from '../shared/host'
import { appleMusicPlayer, pauseAppleMusicWithGame } from './apps/music/pauseWithGame'
import { BRIGHTNESS_STEP, keybinds, stepped } from './apps/keybinds'
import { oneAtATime } from './apps/oneAtATime'
import { pauseSpotifyWithGame, spotifyPlayer } from './apps/spotify/pauseWithGame'
import { pauseYouTubeWithGame, youtubePlayer } from './apps/youtube/pauseWithGame'
import { bilibiliPlayer, pauseBilibiliWithGame } from './apps/youtube/bilibiliPlayer'
import { pauseYouTubeMusicWithGame, youtubeMusicPlayer } from './apps/youtubeMusic/pauseWithGame'
import { pausePlayerWithGame, playerAppPlayer } from './apps/player/pauseWithGame'
import { pauseRadioWithGame, radioPlayer } from './apps/radio/pauseWithGame'
import { pauseQqMusicWithGame, qqMusicPlayer } from './apps/qq/pauseWithGame'
import { kugouPlayer, pauseKuGouWithGame } from './apps/kugou/pauseWithGame'
import { kuwoPlayer, pauseKuwoWithGame } from './apps/kuwo/pauseWithGame'
import { neteasePlayer, pauseNeteaseWithGame } from './apps/netease/pauseWithGame'
import { pauseSafariWithGame, safariPlayer } from './apps/safari/pauseWithGame'
import { webappPlayer } from './apps/web/player'
import { pauseWebAppWithPower } from './apps/web/pauseWithPower'
import './performance.css'
import { followWallpaperRotation } from './state/wallpaperRotation'
import { quietWhileReversing } from './reverse/quiet'
import { ReverseCamera } from './reverse/ReverseCamera'
import { AppScreen } from './apps/AppScreen'
import { BootScreen } from './boot/BootScreen'
import { ClusterFeed } from './cluster/ClusterFeed'
import { Dashboard } from './dashboard/Dashboard'
import { Home } from './home/Home'
import { followTruckersMp } from './maps/truckersmp'
import { logGuidance } from './maps/guidanceLog'
import { routeClicksDuringTransitions } from './shell/clickThrough'
import { installDragScroll } from './shell/dragScroll'
import { Cursor } from './shell/Cursor'
import { Shell } from './shell/Shell'
import { showBrightness, showVolume } from './shell/volumeShown'
import { type Route, routeKey } from './state/navigation'
import { nextPhaseAt, type PowerPhase } from './state/power'
import { meterFrames } from './state/frameMeter'
import { connectHost, useCabin, useLive } from './state/store'
import { useText } from './state/text'
import { followTimeZone } from './state/timeZone'

/**
 * Plain browser previews have no truck to power the screen; they show it as if the electrics were on.
 * `?power` simulates the real sequence there too (drive it with `useCabin.getState().powerEvent`).
 */
const FOLLOW_POWER = isInHost() || new URLSearchParams(location.search).has('power')

/** The cab's music players, and Safari's pages' sound (it plays one at a time with them, owner 2026-11-07). */
const PLAYERS = [
  webappPlayer,
  youtubePlayer,
  bilibiliPlayer,
  spotifyPlayer,
  appleMusicPlayer,
  youtubeMusicPlayer,
  qqMusicPlayer,
  neteasePlayer,
  kugouPlayer,
  kuwoPlayer,
  playerAppPlayer,
  radioPlayer,
  safariPlayer,
]

providePluginPlayers(PLAYERS)

/** The in-cabin screen: the shell around the screen for the current route, after the boot sequence. */
export function CabinApp() {
  const route = useCabin((state) => state.navigation.route)
  const session = useCabin((state) => state.screenSession)
  const pluginActive = usePlugins(state => state.active)
  const phase = useCabin((state) => state.power.phase)
  // The false mode (Settings › Display & Performance): a class on <html>, so the stylesheet
  // (false.css) gives up the map's 3D buildings and other effects to run lighter.
  useEffect(() => {
    document.documentElement.classList.toggle('false', false)
  }, [false])

  useEffect(() => connectHost(), [])
  // YouTube, Spotify, Apple Music, YouTube Music and Player pause with the game (its menu, tabbing out) and play
  // on after.
  useEffect(() => pauseYouTubeWithGame(), [])
  useEffect(() => pauseBilibiliWithGame(), [])
  useEffect(() => pauseSpotifyWithGame(), [])
  useEffect(() => pauseAppleMusicWithGame(), [])
  useEffect(() => pauseYouTubeMusicWithGame(), [])
  useEffect(() => pausePlayerWithGame(), [])
  useEffect(() => pauseRadioWithGame(), [])
  useEffect(() => pauseQqMusicWithGame(), [])
  useEffect(() => pauseNeteaseWithGame(), [])
  useEffect(() => pauseKuGouWithGame(), [])
  useEffect(() => pauseKuwoWithGame(), [])
  useEffect(() => pauseSafariWithGame(), [])
  // One of them at a time: the newest to start plays on, the others pause (apps/oneAtATime.ts).
  useEffect(() => oneAtATime(PLAYERS), [])
  // A different wallpaper at each power-up (Settings › Wallpaper, state/wallpaperRotation.ts).
  useEffect(() => followWallpaperRotation(), [])
  // The music falls quiet while the truck reverses, the camera's screen taking the cab.
  useEffect(() => quietWhileReversing(PLAYERS), [])

  // The web app's sites: the electrics going off, as Apple Music does.
  useEffect(() => pauseWebAppWithPower(), [])
  // The player's keybinds pressed in the game: the music's volume, or play/pause (apps/keybinds.ts).
  useEffect(() => followKeybinds(), [])
  // The clock where the truck is: its country's time zone, as the game's own clock (state/timeZone.ts).
  useEffect(() => followTimeZone(), [])
  // TruckersMP: its other players, read while the game runs under it (the map's dots, a route's traffic).
  useEffect(() => followTruckersMp(), [])
  // The page's own frames while the game runs, for the host's false line (state/frameMeter.ts).
  useEffect(() => meterFrames(), [])
  // The guidance shown, every 30 s with a route, for the host's log (maps/guidanceLog.ts).
  useEffect(() => logGuidance(), [])
  useEffect(() => routeClicksDuringTransitions(), [])
  // Lists follow a drag, as on a touch screen (the cab has a mouse).
  useEffect(() => installDragScroll(), [])
  // The page's language, so text set in capitals follows its rules (Turkish: i to İ, not I).
  const { locale } = useText()
  useEffect(() => {
    document.documentElement.lang = locale
  }, [locale])
  usePowerClock()
  const entering = usePowerOnEntry(phase)
  // For the host's startup log: when each boot screen comes up.
  useEffect(() => postToHost({ type: 'startup', stage: `power ${phase}` }), [phase])

  const powered = !FOLLOW_POWER || phase === 'on'

  return (
    <Shell
      entering={entering}
      overlay={
        <>
          {FOLLOW_POWER && phase !== 'on' && <BootScreen phase={phase} />}
          {/* In a plain browser the system cursor is there already. */}
          {isInHost() && <Cursor />}
        </>
      }
    >
      {/* The reversing camera takes the whole screen while the truck is in reverse (*/}
      {/* reverse/ReverseCamera.tsx): the game's own picture there instead of the cabin. */}
      {powered && <ReverseCamera />}
      {/* The screen mounts when the power is on, and fades in after the boot. */}
      {powered && (pluginActive ? <PluginScreen /> : <Screens key={session} route={route} />)}
      {/* What the truck's instrument cluster draws, written for its page (Settings › Instrument Cluster). */}
      <ClusterFeed />
    </Shell>
  )
}

/** Acts on each keybind pressed in the game, for the cab's players, showing a volume it sets; the brightness keys
 * step the screen's brightness (as Settings' slider sets it), shown as the volume is. Returns the function that
 * stops it. */
function followKeybinds(): () => void {
  const binds = keybinds(PLAYERS)
  const stop = useLive.subscribe((live, before) => {
    if (!live.keybind || live.keybind.count === before.keybind?.count) return
    const { action } = live.keybind
    if (action === 'brightnessDown' || action === 'brightnessUp') {
      const { brightness, setBrightness } = useCabin.getState()
      const level = stepped(brightness, action === 'brightnessUp' ? 1 : -1, BRIGHTNESS_STEP)
      setBrightness(level)
      showBrightness(level)
      return
    }
    const shown = binds.press(action)
    if (shown) showVolume(shown.volume)
  })
  return () => {
    stop()
    binds.stop()
  }
}

/** Must match --motion-duration in shell.css: how long the first screen takes to fade in. */
const ENTRY_MS = 650

/** True for the first moments after the power sequence ends, while the first screen fades in. */
function usePowerOnEntry(phase: PowerPhase): boolean {
  const [entering, setEntering] = useState(false)
  // Adjusting state during render: the phase is a prop-like value this state follows.
  const [lastPhase, setLastPhase] = useState(phase)
  if (phase !== lastPhase) {
    setLastPhase(phase)
    if (phase === 'on') setEntering(true)
  }
  useEffect(() => {
    if (!entering) return
    const timer = setTimeout(() => setEntering(false), ENTRY_MS)
    return () => clearTimeout(timer)
  }, [entering])
  return entering
}

/** Advances timed power phases (splash, connecting) when their time is up. A timer may fire a little early
 * (browsers round its delay down to whole milliseconds), so its tick says the moment it was set for, at the
 * earliest: a tick that didn't advance the phase would leave it there, with no timer left to try again. */
function usePowerClock() {
  const power = useCabin((state) => state.power)
  const powerEvent = useCabin((state) => state.powerEvent)
  useEffect(() => {
    const due = nextPhaseAt(power)
    if (due === null) return
    const wait = Math.ceil(Math.max(0, due - performance.now()))
    const timer = setTimeout(() => powerEvent({ type: 'tick', at: Math.max(performance.now(), due) }), wait)
    return () => clearTimeout(timer)
  }, [power, powerEvent])
}

/** Must match --switch-duration in shell/transitions.css. */
const SWITCH_MS = 420

/**
 * The screen for the route. Home and the Dashboard trade places live: the old one stays a moment, moving
 * and fading out while the new one comes in (shell/transitions.css). Any other change swaps at once; app
 * launches are animated by View Transitions (state/launch.ts). A press during a switch starts the next one
 * from wherever things are.
 */
function Screens({ route }: { route: Route }) {
  const [shown, setShown] = useState(route)
  const [leaving, setLeaving] = useState<{ route: Route; to: 'home' | 'dashboard' } | null>(null)

  // Adjusting state during render: the shown screen follows the route.
  if (routeKey(route) !== routeKey(shown)) {
    const betweenBases = shown.kind !== 'app' && route.kind !== 'app'
    setLeaving(betweenBases ? { route: shown, to: route.kind as 'home' | 'dashboard' } : null)
    setShown(route)
  }

  // The switch ends when its animation does: it starts on the first frame after the change, which a busy
  // page draws late (the Dashboard starting its map), so a timer from the change would cut it off before
  // its end. The timer is there only for an animation that never runs.
  useEffect(() => {
    if (!leaving) return
    const timer = setTimeout(() => setLeaving(null), SWITCH_MS * 3)
    return () => clearTimeout(timer)
  }, [leaving])

  const switching = leaving ? ` to-${leaving.to}` : ''
  return (
    <>
      {leaving && (
        <div key={`out:${routeKey(leaving.route)}`} className={`screen-slot leaving${switching}`} aria-hidden>
          <RouteScreen route={leaving.route} />
        </div>
      )}
      <div
        key={routeKey(shown)}
        className={leaving ? `screen-slot entering${switching}` : 'screen-slot'}
        // Its own animation, not one of its icons' (theirs bubble up here too).
        onAnimationEnd={(event) => {
          if (leaving && event.target === event.currentTarget) setLeaving(null)
        }}
      >
        <RouteScreen route={shown} />
      </div>
    </>
  )
}

/** The screen of one route. */
function RouteScreen({ route }: { route: Route }) {
  switch (route.kind) {
    case 'home':
      return <Home />
    case 'dashboard':
      return <Dashboard />
    case 'app':
      return <AppScreen app={route.app} />
  }
}
