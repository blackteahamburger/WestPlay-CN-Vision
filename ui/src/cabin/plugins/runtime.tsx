import * as React from 'react'
import * as jsxRuntime from 'react/jsx-runtime'
import { createRoot } from 'react-dom/client'
import { create } from 'zustand'
import { useShallow } from 'zustand/react/shallow'
import maplibre from 'maplibre-gl'
import { cabClock, logToHost } from '../../shared/host'
import { formatGameTime, formatTripDistance, formatTripTime, roadSpeed } from '../../shared/format'
import { MapView } from '../dashboard/MapView'
import { usePlaces, nearestOfKind } from '../maps/places'
import { placesAhead } from '../maps/alongRoute'
import { PlaceCard, PlaceList, useTruckAt, answerText as routeAnswerText } from '../maps/Destinations'
import { useGuidance, instructionFor } from '../maps/GuidanceCard'
import { guidanceOf } from '../maps/guidance'
import { ManeuverGlyph } from '../maps/ManeuverGlyph'
import { liveRouteProgress, recentreLiveMap } from '../maps/liveMap'
import { paintFor } from '../maps/style'
import { bearingOf } from '../maps/camera'
import { toLngLat, fromLngLat } from '../maps/projection'
import { changeRoute, planRoutes, followRoute } from '../maps/routeChange'
import { useClockStyle, useLook } from '../state/hooks'
import { useText } from '../state/text'
import { useCabin, useLive } from '../state/store'
import { isAppId } from '../state/apps'
import { API_VERSION, HOST_MARKER, loadPlugins, type Manifest } from './loader'
import { currentCab, onCab } from '../apps/cabSound'
import { pluginMap } from './mapBridge'
import { duckMusic } from './media'
import { readOnly } from './readonly'

export interface PluginApp {
  id: string
  name: string
  icons: { light: string; dark: string }
  launcher?: number
  sidebar?: number
  occupiesMap?: boolean
  render(container: HTMLElement, api: PluginAPI): void | (() => void)
}
type OwnedApp = PluginApp & { owner: string; api: PluginAPI; fail(error: unknown): void }
type Overlay = { owner: string; component: React.ComponentType<{ laneApp: string; dashboard: boolean }>; app: string; position: 'content' | 'hud' }
/** A plugin's picture on the truck's instrument cluster, as its `plugin.json` declares it (`clusterCard`): the
 * settings' switch says `setting`, and the cluster page fills itself with `page` while its own key has it showing. */
export interface ClusterCardEntry {
  /** The plugin that declared it. */
  owner: string
  /** The mode's name (the cluster page says it as it flips to it). */
  title: string
  /** The switch's words in the settings. */
  setting: string
  /** The page, whole (`https://westplay.cabin/plugins/<id>/…`). */
  page: string
}
export const usePlugins = create<{
  apps: OwnedApp[]
  overlays: Overlay[]
  cards: ClusterCardEntry[]
  active: string | null
  lastMap: string | null
}>(() => ({ apps: [], overlays: [], cards: [], active: null, lastMap: null }))
export function openPluginApp(id: string) {
  const app = usePlugins.getState().apps.find(a => a.id === id)
  if (!app) return
  usePlugins.setState({ active: id, ...(app.occupiesMap ? { lastMap: id } : {}) })
}

/** 主窗口「地图」页那张卡片按下的按钮，写成插件目录里的 `command.json`（`{action, at}`，见
 * `ui/assets/plugin-card`）。车机这边每 1.2 秒读一次：读到新的一条，先在窗口上派发
 * `westplay-plugin-command`（插件自己听），再把该插件的 launcher 应用打开——百步的静默地图渲染、
 * 报错打包都跑在它自己的窗口里。第一次读到的那份只记下时间，不当命令执行。 */
export function watchPluginCommands() {
  const seen = new Map<string, number>()
  let ids: string[] = []
  const tick = async () => {
    if (!ids.length) {
      try {
        const list: unknown = await (await fetch('/plugins/plugins.json', { cache: 'no-store' })).json()
        if (Array.isArray(list)) ids = list.filter((id): id is string => typeof id === 'string' && /^[a-z0-9][a-z0-9_-]{0,63}$/.test(id))
      } catch { /* no plugin list yet */ }
    }
    for (const id of ids) {
      try {
        const response = await fetch(`/plugins/${id}/command.json`, { cache: 'no-store' })
        if (!response.ok) continue
        const command = (await response.json()) as { action?: unknown; at?: unknown }
        if (!command || typeof command.at !== 'number') continue
        const before = seen.get(id)
        seen.set(id, command.at)
        if (before === undefined || before === command.at) continue
        window.dispatchEvent(new CustomEvent('westplay-plugin-command', { detail: { id, action: command.action, at: command.at } }))
        const app = usePlugins.getState().apps.find(a => a.owner === id && a.launcher !== undefined)
        if (app) openPluginApp(app.id)
      } catch { /* nothing to read */ }
    }
  }
  tick()
  setInterval(tick, 1200)
}
useCabin.subscribe((state, before) => {
  if (state.screenSession !== before.screenSession) usePlugins.setState({ active: null, lastMap: null })
  else if (state.navigation !== before.navigation) usePlugins.setState({ active: null, ...(state.navigation.route.kind === 'app' && state.navigation.route.app === 'maps' ? { lastMap: null } : {}) })
})
function liveData() { return readOnly(useLive.getState()) }
let cabinSource: ReturnType<typeof useCabin.getState> | undefined
let cabinSnapshot: { refreshRate: ReturnType<typeof useCabin.getState>['refreshRate']; trafficLights: boolean; performanceMode: boolean; appearanceMode: ReturnType<typeof useCabin.getState>['appearanceMode']; textSize: number }
function cabinData() {
  const s = useCabin.getState()
  if (s !== cabinSource) { cabinSource = s; cabinSnapshot = readOnly({ refreshRate: s.refreshRate, trafficLights: s.trafficLights, performanceMode: false, appearanceMode: s.appearanceMode, textSize: s.textSize }) }
  return cabinSnapshot
}
function readonlyStore<T>(get: () => T, subscribe: (callback: () => void) => () => void) {
  const useSelection = <R,>(select: (state: T) => R) => {
    // Subscribe to the original store, select read-only data; selectors may memoize via useShallow.
    const getSelection = React.useCallback(() => select(get()), [select])
    return React.useSyncExternalStore(subscribe, getSelection, getSelection)
  }
  return Object.assign(useSelection, { getState: get, subscribe })
}
const live = readonlyStore(liveData, callback => useLive.subscribe(() => callback()))
const cabin = readonlyStore(cabinData, callback => useCabin.subscribe(() => callback()))

function makeScope(manifest: Manifest) {
  let alive = true
  let committed = false
  let reported = false
  let failureHandler: (() => void) | undefined
  const stops: (() => void)[] = []
  const apps: OwnedApp[] = []
  const overlays: Overlay[] = []
  const report = (error: unknown) => {
    if (!reported) { reported = true; console.warn(`[plugin:${manifest.id}]`, error); logToHost(`[plugin:${manifest.id}] ${String(error)}`) }
  }
  const dispose = () => {
    if (!alive) return
    alive = false
    for (const stop of stops.splice(0).reverse()) try { stop() } catch { /* best effort */ }
    duckMusic(manifest.id, false)
    usePlugins.setState(s => ({ apps: s.apps.filter(a => a.owner !== manifest.id), overlays: s.overlays.filter(a => a.owner !== manifest.id), cards: s.cards.filter(c => c.owner !== manifest.id), active: apps.some(a => a.id === s.active) ? null : s.active, lastMap: apps.some(a => a.id === s.lastMap) ? null : s.lastMap }))
  }
  const fail = (error: unknown) => { report(error); dispose(); failureHandler?.() }
  const own = (stop: () => void) => { let stopped = false; const once = () => { if (stopped) return; stopped = true; stop() }; if (!alive) once(); else stops.push(once); return once }
  const ensure = () => { if (!alive) throw Error('Plugin scope is closed') }
  const asset = (relative: string) => new URL(relative, `${location.origin}/plugins/${manifest.id}/`).href
  // The cluster card this plugin declared, in the settings and on the cluster (`plugin.json`'s `clusterCard`).
  const card: ClusterCardEntry | null = manifest.clusterCard
    ? { owner: manifest.id, title: manifest.clusterCard.title, setting: manifest.clusterCard.setting, page: asset(manifest.clusterCard.page) }
    : null
  const api = {
    version: API_VERSION,
    id: manifest.id,
    asset,
    log: (message: string) => { if (alive) logToHost(`[plugin:${manifest.id}] ${String(message).slice(0, 4000)}`) },
    apps: {
      register(app: PluginApp) {
        ensure()
        if (!app || !/^[a-zA-Z0-9_-]{1,64}$/.test(app.id) || isAppId(app.id) || !app.name || typeof app.render !== 'function' || apps.some(a => a.id === app.id) || usePlugins.getState().apps.some(a => a.id === app.id)) throw Error('Invalid/duplicate plugin app')
        apps.push({ ...app, icons: { light: asset(app.icons.light), dark: asset(app.icons.dark) }, owner: manifest.id, api, fail })
      },
      open: (id: string) => { ensure(); if (apps.some(a => a.id === id)) openPluginApp(id) },
    },
    state: { live, cabin, useLook, useText, useClockStyle },
    map: {
      current: pluginMap.current,
      library: maplibre,
      signImage: (name: string) => pluginMap.current()?.map.getImage(`signs:${name}`),
      toLngLat, fromLngLat, bearingOf, paintFor,
      onFrame(callback: Parameters<typeof pluginMap.onFrame>[0]) {
        ensure()
        return own(pluginMap.onFrame((...args) => { if (!alive) return; try { return callback(...args) } catch (error) { fail(error) } }))
      },
      routeProgress: liveRouteProgress,
      recentre: recentreLiveMap,
      measure(text: string, font = getComputedStyle(document.documentElement).font) { const ctx = document.createElement('canvas').getContext('2d'); if (!ctx) return 0; ctx.font = font; return ctx.measureText(text).width },
      font: () => getComputedStyle(document.documentElement).fontFamily,
    },
    navigation: { changeRoute, planRoutes, followRoute, guidanceOf, useGuidance, instructionFor, routeAnswerText },
    places: { usePlaces, useTruckAt, along: placesAhead, nearby: nearestOfKind },
    audio: {
      duck: (on: boolean) => { if (alive) duckMusic(manifest.id, on) },
      // The truck's own speakers, the driver's head, the camera and the tone, as the host tells this page them
      // (`cab_sound.js`'s numbers, `apps/cabSound.ts`): a plugin's own voice can be placed there too (百步
      // 2026-12-07's request — its navigation voice through the cab, not in front of the face).
      cab: () => currentCab(),
      onCab(callback: (cab: ReturnType<typeof currentCab>) => void) {
        ensure()
        return own(onCab((cab) => { if (!alive) return; try { callback(cab) } catch (error) { fail(error) } }))
      },
    },
    storage: {
      get<T>(key: string, fallback: T): T { try { return JSON.parse(localStorage.getItem(`westplay.plugins.${manifest.id}.${key}`) ?? 'null') ?? fallback } catch { return fallback } },
      set(key: string, value: unknown) { ensure(); localStorage.setItem(`westplay.plugins.${manifest.id}.${key}`, JSON.stringify(value)) },
    },
    lifecycle: {
      add: own,
      interval(callback: () => void, ms: number) { ensure(); const timer = setInterval(() => { if (alive) try { callback() } catch (error) { fail(error) } }, Math.max(ms, 16)); return own(() => clearInterval(timer)) },
    },
    dashboard: {
      overlay(app: string, component: Overlay['component'], position: Overlay['position'] = 'hud') { ensure(); overlays.push({ owner: manifest.id, app, component, position }) },
    },
    ui: { React, jsx: jsxRuntime, useShallow, MapView, PlaceCard, PlaceList, ManeuverGlyph,
      format: { cabClock, formatGameTime, formatTripDistance, formatTripTime, roadSpeed },
      render(container: HTMLElement, element: React.ReactNode) { ensure(); const root = createRoot(container); root.render(<PluginBoundary fail={fail}>{element}</PluginBoundary>); return () => root.unmount() },
    },
  }
  return { api, dispose, setFailureHandler(callback: () => void) { failureHandler = callback }, commit() { ensure(); if (apps.some(a => usePlugins.getState().apps.some(b => b.id === a.id))) throw Error('Duplicate plugin app'); committed = true; usePlugins.setState(s => ({ apps: [...s.apps, ...apps].sort((a, b) => (a.launcher ?? 999) - (b.launcher ?? 999)), overlays: [...s.overlays, ...overlays], cards: [...s.cards.filter(c => c.owner !== manifest.id), ...(card ? [card] : [])] })) }, get committed() { return committed } }
}
export type PluginAPI = ReturnType<typeof makeScope>['api']

export function installPlugins() {
  // Kept in the cabin bundle as well as the HTML meta tag for installer detection.
  console.debug(HOST_MARKER)
  void loadPlugins({
    origin: location.origin,
    fetch: async (url, signal) => { const r = await fetch(url, { signal, cache: 'no-cache' }); if (!r.ok) throw Error(`HTTP ${r.status}`); return r.json() },
    importModule: url => import(/* @vite-ignore */ url),
    style: (url, signal) => new Promise((resolve, reject) => {
      const link = document.createElement('link'); link.rel = 'stylesheet'; link.href = url
      const cancel = () => { link.remove(); reject(Error('Style loading aborted')) }
      signal.addEventListener('abort', cancel, { once: true })
      link.onload = () => resolve(() => { signal.removeEventListener('abort', cancel); link.remove() })
      link.onerror = () => { signal.removeEventListener('abort', cancel); link.remove(); reject(Error('Style loading failed')) }
      document.head.append(link)
    }),
    scope: makeScope,
    report: (id, error) => { console.warn(`[plugin:${id}]`, error); logToHost(`[plugin:${id}] ${String(error)}`) },
  }).then(dispose => window.addEventListener('pagehide', dispose, { once: true }))
}
class PluginBoundary extends React.Component<{ fail(error: unknown): void; children: React.ReactNode }, { failed: boolean }> {
  state = { failed: false }
  static getDerivedStateFromError() { return { failed: true } }
  componentDidCatch(error: unknown) { this.props.fail(error) }
  render() { return this.state.failed ? null : this.props.children }
}
export function PluginButton({ app, home = false }: { app: OwnedApp; home?: boolean }) {
  const { appearance } = useLook()
  const active = usePlugins(s => s.active)
  const icon = app.icons[appearance]
  return <button type="button" className={home ? 'app' : undefined} data-app={app.id} aria-label={app.name} aria-current={active === app.id ? 'page' : undefined} onClick={() => openPluginApp(app.id)}><img src={icon} alt="" />{home && <span className="label">{app.name}</span>}</button>
}
function MountedApp({ app }: { app: OwnedApp }) {
  const ref = React.useRef<HTMLDivElement>(null)
  React.useLayoutEffect(() => {
    try {
      const stop = app.render(ref.current!, app.api)
      return () => { try { stop?.() } catch (error) { app.fail(error) } }
    } catch (error) { app.fail(error) }
  }, [app])
  return <div ref={ref} className="screen app-window" data-plugin={app.owner} />
}
export function PluginScreen() {
  const active = usePlugins(s => s.active)
  const app = usePlugins(s => s.apps).find(a => a.id === active)
  return app ? <PluginBoundary fail={app.fail}><MountedApp app={app} /></PluginBoundary> : null
}
export function PluginMapOverlays({ app, position, dashboard }: { app: string; position: Overlay['position']; dashboard: boolean }) {
  const overlays = usePlugins(s => s.overlays)
  const apps = usePlugins(s => s.apps)
  return <>{overlays.filter(o => o.app === app && o.position === position).map((o, i) => {
    const registered = apps.find(a => a.owner === o.owner && a.id === app)
    return registered ? <PluginBoundary key={`${o.owner}:${i}`} fail={registered.fail}><o.component laneApp={app} dashboard={dashboard} /></PluginBoundary> : null
  })}</>
}
export function PluginDashboardMap() {
  const id = usePlugins(s => s.lastMap)
  return <MapView pluginApp={id ?? undefined} />
}
