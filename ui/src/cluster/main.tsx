import { type ComponentType, StrictMode, useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import './cluster.css'
import { type Step, type TurnKind } from '../cabin/maps/guidance'
import { ManeuverGlyph } from '../cabin/maps/ManeuverGlyph'
import type { NavMapProps } from './nav'

/**
 * WestPlay's page on the truck's instrument cluster (the original's 仪表盘): the speed and the engine's, the song
 * playing, and the trip's numbers, drawn 1280 x 480 (the digital clusters' 1440 x 540 window's shape, the host
 * laying it out and the game stretching it back). Read-only: the page takes no clicks.
 *
 * The cabin page tells it what to draw through the same origin's `localStorage` (`westplay-cluster`, written by its
 * `ClusterFeed` every few hundred milliseconds while the app shows the cluster): telemetry, the truck and the song
 * Now Playing shows. Nothing here talks to the host.
 */

interface ClusterData {
  /** When the cabin page wrote it (ms). */
  at: number
  /** km/h. */
  speed: number
  /** The engine's, revolutions a minute. */
  rpm: number
  /** What the dashboard shows: "12", "R", "N", "P". */
  gear: string
  /** 0..1. */
  fuel: number
  /** km. */
  range: number
  /** km. */
  odo: number
  /** km/h; 0 when the game knows none. */
  limit: number
  /** The air pressure's tank (psi) and the AdBlue left (litres): the truck's own rows. */
  air: number
  adblue: number
  /** Litres a hundred kilometres, off the range the game has left (0 when it knows none): under the engine's ring. */
  per100?: number
  /** The cruise control's speed, km/h; 0 when it's off. */
  cruise: number
  title: string
  by: string
  artwork: string | null
  playing: boolean
  /** The app playing it: "kugou", "netease", "player", … (the card says which). */
  source: string
  /** The truck's lamps, top middle: the parking (示廓灯), dipped and main beams, and both indicators. */
  lights?: {
    parking: boolean
    low: boolean
    high: boolean
    left: boolean
    right: boolean
  }
  /** The parking brake is set: the red (P) lamp beside the others (owner 2026-12-01). */
  parkingBrake?: boolean
  /** The navigation map in the middle is on (Settings › Display & Performance), and where the truck is. */
  nav?: boolean
  /** What the middle shows: the map, or the song Now Playing. The cluster keeps that itself, flipping it on the
   * cluster's own key (I) presses the cabin page counts (`toggles`), and remembering it across trucks
   * (`localStorage`, `MODE_KEY`). */
  toggles?: number
  /** The turn ahead, as the cabin's own card says it (the game's junctions and distance left): what to do, the
   * angle it turns by, a roundabout's exit, and how far, metres (the game's). `null` without a route. */
  guide?: { turn: string; angle: number; exit: number | null; distance: number } | null
  /** The truck's place on the game's ground plane (metres: x east, z south), and its heading in turns. */
  pos?: [number, number]
  heading?: number
}

/** The route the navigation map draws, and the map's folder (its own key: long, and rarely changed). */
interface NavData {
  at: number
  /** `https://westplay.maps/<folder>`. */
  base: string
  built: number | null
  /** The route's points, in the game's ground plane. */
  line: number[][]
}

const KEY = 'westplay-cluster'
const NAV_KEY = 'westplay-nav'
/** What the cluster's middle shows, kept here so a truck changed (the page reloaded) keeps it (owner 2026-11-29).
 * Beside the map and the song, a plugin's own card (`plugin:<id>`, 百步 2026-12-07). */
const MODE_KEY = 'westplay-cluster-mode'
/** Older than this, the data is a page that stopped writing (the app closed): the cluster draws nothing. */
const STALE_MS = 5000
/** The cabin page's settings (its own store, `westplay.cabin`): the switch that adds a plugin's card to the
 * cluster's key is one of them (`pluginCluster`). The demo's copy is the second name, the onboarding's. */
const CABIN_KEYS = ['westplay.cabin', 'westplay.cabin.demo']
/** A plugin's card is a page of its own in the plugin's folder, same origin: it reads what the cabin page writes. */
interface PluginCard {
  /** The plugin's id. */
  id: string
  /** The mode's name (`plugin.json`). */
  title: string
  /** The page, whole. */
  page: string
}

function readMode(): string {
  try {
    return localStorage.getItem(MODE_KEY) ?? 'nav'
  } catch {
    return 'nav'
  }
}

function writeMode(mode: string) {
  try {
    localStorage.setItem(MODE_KEY, mode)
  } catch {
    // A WebView that refuses it: the truck changed, the cluster starts on the map again.
  }
}

/** Whether the player turned a plugin's card on (Settings › Display & Performance, under Instrument Cluster). */
function cardsWanted(): boolean {
  for (const key of CABIN_KEYS) {
    try {
      const text = localStorage.getItem(key)
      if (!text) continue
      const stored = JSON.parse(text) as { state?: { pluginCluster?: unknown } }
      if (stored?.state?.pluginCluster === true) return true
    } catch {
      // A store this page can't read (half written): the card stays off, as it ships.
    }
  }
  return false
}

/** The plugins that declared a card on the cluster, in the discovery list's order (`plugin.json`'s `clusterCard`). */
async function readCards(): Promise<PluginCard[]> {
  try {
    const list: unknown = await (await fetch('/plugins/plugins.json', { cache: 'no-cache' })).json()
    if (!Array.isArray(list)) return []
    const cards: PluginCard[] = []
    for (const id of list) {
      if (typeof id !== 'string' || !/^[a-z0-9][a-z0-9_-]{0,63}$/.test(id)) continue
      try {
        const response = await fetch(`/plugins/${id}/plugin.json`, { cache: 'no-cache' })
        if (!response.ok) continue
        const manifest = (await response.json()) as { clusterCard?: { title?: unknown; page?: unknown } }
        const page = manifest?.clusterCard?.page
        // The path's own shape, as the loader keeps it: inside the plugin's folder, and never a scheme.
        if (typeof page !== 'string' || !page || page.startsWith('/') || /[\\?#%:]/.test(page)) continue
        if (page.split('/').some((part) => !part || part === '.' || part === '..')) continue
        const title = manifest?.clusterCard?.title
        cards.push({ id, title: typeof title === 'string' && title ? title : id, page: `/plugins/${id}/${page}` })
      } catch {
        // A plugin without a manifest that parses: no card.
      }
    }
    return cards
  } catch {
    return []
  }
}

function read(): ClusterData | null {
  try {
    const text = localStorage.getItem(KEY)
    if (!text) return null
    const data = JSON.parse(text) as ClusterData
    return typeof data?.at === 'number' ? data : null
  } catch {
    return null
  }
}

function readNav(): NavData | null {
  try {
    const text = localStorage.getItem(NAV_KEY)
    if (!text) return null
    const data = JSON.parse(text) as NavData
    return typeof data?.at === 'number' && typeof data.base === 'string' ? data : null
  } catch {
    return null
  }
}

/** A ring 0..1 filled, `from` to `to` degrees (0 at the top, clockwise), drawn as an SVG arc. */
function ring(filled: number, radius: number): string {
  const start = -135
  const sweep = 270 * Math.min(Math.max(filled, 0), 1)
  // A sweep past half a turn needs the large-arc flag, or the arc takes the short way round and the
  // fill turns into a wedge (it did: high revs drew a filled blob under the number).
  const large = sweep > 180 ? 1 : 0
  const at = (degrees: number) => {
    const radians = ((degrees - 90) * Math.PI) / 180
    return [64 + radius * Math.cos(radians), 64 + radius * Math.sin(radians)] as const
  }
  const [x1, y1] = at(start)
  const [x2, y2] = at(start + sweep)
  return `M ${x1} ${y1} A ${radius} ${radius} 0 ${large} 1 ${x2} ${y2}`
}

/** A value that reaches its target over about `ms`, easing out: each frame closes part of what is left of the gap,
 * so a target that moves again mid-way is followed on from where the value is, never snapped back. */
function useEased(target: number, ms: number, on: boolean): number {
  const [live, setLive] = useState(target)
  const want = useRef(target)
  const shown = useRef(target)
  want.current = target
  useEffect(() => {
    if (!on) return
    let frame = 0
    let last = performance.now()
    const step = (at: number) => {
      const dt = Math.min(80, at - last)
      last = at
      const gap = want.current - shown.current
      if (Math.abs(gap) < 0.002) {
        shown.current = want.current
        setLive(want.current)
        return
      }
      shown.current += gap * (1 - Math.exp(-dt / (ms / 2.6)))
      setLive(shown.current)
      frame = requestAnimationFrame(step)
    }
    frame = requestAnimationFrame(step)
    return () => cancelAnimationFrame(frame)
  }, [target, ms, on])
  return on ? live : target
}

function Dial({
  value,
  of,
  unit,
  label,
  accent,
  decimals = 0,
  sweep = false,
  note,
  alarm = false,
}: {
  value: number
  of: number
  unit: string
  label: string
  accent: string
  /** Places after the point the number is shown to (the engine's, in thousands, to one). */
  decimals?: number
  /** The ring sweeps round to its value instead of jumping to it: the engine's, 0 to 500 as it starts (owner
   * 2026-11-29, 「给这一段的转速条加上过渡」). */
  sweep?: boolean
  /** Under the number, its unit's side: the cruise control's speed (owner 2026-12-01, 「ACC 速度显示改到速度数字
   * 下面」; it used to sit in the lamps' row, at the right). */
  note?: string
  /** The number in the dashboards' red: the speed past the limit's (owner 2026-12-11, 「时速超过限速时数字变红」). */
  alarm?: boolean
}) {
  // The ring follows what the number says: a sliver of 0.4 km/h would leave a lone dot at the ring's start.
  const shown = decimals > 0 ? value.toFixed(decimals) : String(Math.round(value))
  const filled = of > 0 ? Math.min(Math.max(value / of, 0), 1) : 0
  // The share the arc is drawn at, eased up to the number's own: the engine's 0 to 500 as it starts would otherwise
  // arrive in one frame (owner 2026-11-29, 「给这一段的转速条加上过渡」). Drawn at its own length, never by a dash
  // offset: that left a stub of arc at its end (a round-capped dot past the last tick, owner 2026-11-29).
  const arc = useEased(filled, 320, sweep)
  const share = sweep ? arc : filled
  return (
    <div className="dial">
      <svg viewBox="0 0 128 128">
        <path className="track" d={ring(1, 52)} />
        {share > 0 && <path className="fill" style={{ stroke: accent }} d={ring(share, 52)} />}
        {Array.from({ length: 9 }, (_, index) => {
          const degrees = -135 + (270 / 8) * index
          const radians = ((degrees - 90) * Math.PI) / 180
          const inner = 44
          const outer = 50
          return (
            <line
              key={index}
              className="tick"
              x1={64 + inner * Math.cos(radians)}
              y1={64 + inner * Math.sin(radians)}
              x2={64 + outer * Math.cos(radians)}
              y2={64 + outer * Math.sin(radians)}
            />
          )
        })}
      </svg>
      <div className="value">
        <strong className={`${alarm ? 'over' : ''}${shown.length > 3 ? ' long' : ''}`}>{shown}</strong>
        <span>{unit}</span>
        <em>{label}</em>
        {note && <span className="course">{note}</span>}
      </div>
    </div>
  )
}

/** The lamps the dashboard shows lit, drawn small: side markers (示廓灯), the dipped beam, the main beam and
 * each indicator; the parking brake's own red (P) lamp at their end. Off, they stay faint (the truck has them). */
function Lamps({ lights, brake }: { lights: ClusterData['lights']; brake: boolean }) {
  const on = (lit: boolean | undefined) => (lit ? 'lamp on' : 'lamp')
  return (
    <div className="lamps" aria-hidden>
      <span className={on(lights?.parking)}>
        {/* The side markers as the truck's own cluster draws them: a triangle each side, pointing in, the light
            going out from them (the owner's 示廓灯 picture, 2026-12-04). */}
        <svg viewBox="0 0 24 24">
          <g fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinejoin="round">
            <path d="M7.9 5.8 11.1 12 7.9 18.2Z" />
            <path d="M16.1 5.8 12.9 12 16.1 18.2Z" />
          </g>
          <g stroke="currentColor" strokeWidth="1.9" strokeLinecap="round">
            <path d="M5.9 7.8 3 6.4M5.3 12H2.2M5.9 16.2 3 17.6" />
            <path d="M18.1 7.8 21 6.4M18.7 12h3.1M18.1 16.2 21 17.6" />
          </g>
        </svg>
      </span>
      <span className={on(lights?.low)}>
        {/* The dipped beam: the lamp's shape with the light going down (the owner's 近光 picture, 2026-12-04). */}
        <svg viewBox="0 0 24 24">
          <path
            d="M11.8 5.9C15.6 6.9 18 9.2 18.8 12 18 14.8 15.6 17.1 11.8 18.1Z"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.9"
            strokeLinejoin="round"
          />
          <g stroke="currentColor" strokeWidth="1.9" strokeLinecap="round">
            <path d="M2.9 8.6 9.7 5.9M2.7 11.5 9.5 8.8M2.7 14.4 9.5 11.7M2.9 17.3 9.7 14.6" />
          </g>
        </svg>
      </span>
      <span className={`${on(lights?.high)} high`}>
        {/* The main beam: the same lamp, its light straight ahead (the owner's 远光 picture, 2026-12-04). */}
        <svg viewBox="0 0 24 24">
          <path
            d="M11.8 5.9C15.6 6.9 18 9.2 18.8 12 18 14.8 15.6 17.1 11.8 18.1Z"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.9"
            strokeLinejoin="round"
          />
          <g stroke="currentColor" strokeWidth="1.9" strokeLinecap="round">
            <path d="M3 7.1h7M2.6 10.3h7.4M2.6 13.7h7.4M3 16.9h7" />
          </g>
        </svg>
      </span>
      <span className={on(lights?.left)}>
        <svg viewBox="0 0 24 24">
          <path
            fill="currentColor"
            d="M13.5 5.4 5 12l8.5 6.6V14h5.5V10h-5.5z"
            opacity="0.92"
          />
        </svg>
      </span>
      <span className={on(lights?.right)}>
        <svg viewBox="0 0 24 24">
          <path
            fill="currentColor"
            d="M10.5 5.4 19 12l-8.5 6.6V14H5V10h5.5z"
            opacity="0.92"
          />
        </svg>
      </span>
      {/* The parking brake, the (P) the truck's own cluster shows in red. */}
      <span className={'lamp brake' + (brake ? ' on' : '')}>
        <svg viewBox="0 0 24 24">
          <g stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" fill="none">
            <path d="M5.8 6.4Q3 12 5.8 17.6" />
            <path d="M18.2 6.4Q21 12 18.2 17.6" />
            <circle cx="12" cy="12" r="5.6" />
            <path d="M10.4 16.2V7.8h2.1a2.4 2.4 0 0 1 0 4.8h-2.1" />
          </g>
        </svg>
      </span>
    </div>
  )
}

function Cluster({ data, mode }: { data: ClusterData; mode: 'nav' | 'song' }) {
  // The engine's revolutions in thousands (2.5 at the red line), shown to one place: 0.6, 1.5.
  const rpm = data.rpm / 1000
  const fuel = Math.min(Math.max(data.fuel, 0), 1)
  const per100 = data.per100 ?? 0
  // Past the limit, the speed's own number goes red (owner 2026-12-11): a limit known, and the truck over it —
  // half a km/h of slack, so a truck cruising at the limit doesn't flicker in and out.
  const over = data.limit > 0 && data.speed > data.limit + 0.5
  return (
    <div className="cluster">
      <div className="speed-lane">
        <Dial
          value={data.speed}
          of={120}
          unit="km/h"
          label="SPEED"
          accent="#54c7ff"
          note={data.cruise > 0 ? `ACC ${Math.round(data.cruise)}` : undefined}
          alarm={over}
        />
        {/* What gear it's in, small, under the speed. */}
        <div className="gear">{data.gear}</div>
      </div>
      <div className="centre">
        {/* The limit and the lamps, the status row centred as one (owner 2026-12-01: 「状态显示整体重新居中」; the
            cruise control's speed has gone under the speed itself). */}
        <div className="top">
          {data.limit > 0 ? <span className="limit">{Math.round(data.limit)}</span> : null}
          <Lamps lights={data.lights} brake={data.parkingBrake ?? false} />
        </div>
      </div>
      <div className="rpm-lane">
        <Dial value={rpm} of={2.5} unit="1000r/min" label="RPM" accent="#ff8a5c" decimals={1} sweep />
        {/* The hundred kilometres' litres, in the gear's box's room: both rings sit at the same height (owner
            2026-12-04: 「在转速表下面加一个百公里油耗显示」). */}
        <div className="consumption">
          <strong>{per100 > 0 ? Math.min(per100, 99).toFixed(1) : '—'}</strong>
          <span>L/100km</span>
        </div>
      </div>
      <div className="trip">
        <div className="fuel">
          <span>燃油</span>
          <div className="gauge">
            <i style={{ width: `${(fuel * 100).toFixed(0)}%` }} />
          </div>
          <small>{(fuel * 100).toFixed(0)}%</small>
        </div>
        <div className="rows">
          <div>
            <span>续航</span>
            <strong>{Math.round(data.range).toLocaleString()} km</strong>
          </div>
          <div>
            <span>里程</span>
            <strong>{Math.round(data.odo).toLocaleString()} km</strong>
          </div>
          <div>
            <span>气压</span>
            <strong>{Math.round(data.air)} psi</strong>
          </div>
          <div>
            <span>尿素</span>
            <strong>{Math.round(data.adblue)} L</strong>
          </div>
        </div>
        <Card data={data} mode={mode} />
      </div>
    </div>
  )
}

/** How far the turn is said: "378 米" up to a kilometre, "1.2 公里" past it. */
function said(metres: number): [string, string] {
  if (metres >= 1000) return [(metres / 1000).toFixed(1), '公里']
  return [String(Math.max(10, Math.round(metres / 10) * 10)), '米']
}

/** What the turn says, as the cabin's card says it (`cabin/maps/guidance`'s strings). */
function instructionFor(guide: NonNullable<ClusterData['guide']>): string {
  const { turn, exit } = guide
  if (turn === 'arrive') return '到达目的地'
  if (turn === 'roundabout') return `第 ${exit ?? 1} 个出口`
  return (
    {
      'slight-left': '稍向左转',
      left: '左转',
      'sharp-left': '向左急转',
      'slight-right': '稍向右转',
      right: '右转',
      'sharp-right': '向右急转',
      'u-turn': '掉头',
      'keep-left': '靠左行驶',
      'keep-right': '靠右行驶',
      'exit-left': '左侧驶出',
      'exit-right': '右侧驶出',
    }[turn] ?? '直行'
  )
}

/** The guide as a step the glyphs take (`cabin/maps/ManeuverGlyph`), or arriving. */
function stepOf(guide: NonNullable<ClusterData['guide']>): Step {
  return guide.turn === 'arrive'
    ? { kind: 'arrive' }
    : { kind: 'turn', maneuver: { node: 0, turn: guide.turn as TurnKind, angle: guide.angle, exit: guide.exit } }
}

/** The trip's row's card, at its right: the song Now Playing shows, its cover and name; while the cluster's middle
 * shows that song instead of the map, the turn ahead goes there instead (so what the middle gave up isn't lost,
 * owner 2026-11-29). */
function Card({ data, mode }: { data: ClusterData; mode: 'nav' | 'song' }) {
  const guide = mode === 'song' ? (data.guide ?? null) : null
  if (guide) {
    const [far, unit] = said(guide.distance)
    return (
      <div className="card guide">
        <ManeuverGlyph step={stepOf(guide)} size={42} />
        <div className="turn">
          <strong>
            {far}
            <small>{unit}</small>
          </strong>
          <span>{instructionFor(guide)}</span>
        </div>
      </div>
    )
  }
  return (
    <div className={'card' + (data.playing ? ' playing' : '')}>
      <div className="cover">{data.artwork ? <img src={data.artwork} alt="" /> : <span>{data.title.slice(0, 1)}</span>}</div>
      <div className="song">
        <strong>{data.title || 'WestPlay'}</strong>
        <span>{data.by || (data.playing ? '' : '已暂停')}</span>
      </div>
      <div className="bars" aria-hidden>
        <i />
        <i />
        <i />
      </div>
    </div>
  )
}

/** The song Now Playing, big, in the middle while the cluster's own key (I) has it showing that instead of the
 * map: the cover over the name and who it's by, stacked and centred as a truck's own cluster shows it, filling the
 * middle alone (the turn ahead goes to the trip's row's card, `Card`, owner 2026-11-29). */
function Now({ data }: { data: ClusterData }) {
  return (
    <div className={'now' + (data.playing ? ' playing' : '')}>
      <div className="now-cover">
        {data.artwork ? <img src={data.artwork} alt="" /> : <span>{data.title.slice(0, 1) || '♪'}</span>}
      </div>
      <strong className="now-title">{data.title || '未在播放'}</strong>
      <span className="now-by">{data.by}</span>
    </div>
  )
}

function App() {
  const [data, setData] = useState<ClusterData | null>(read)
  const [nav, setNav] = useState<NavData | null>(readNav)
  // The plugins' own cards on the cluster (百步 2026-12-07): the ones that declared one, and whether the player
  // turned them on in the settings. Read from the same origin, as the data is.
  const [cards, setCards] = useState<PluginCard[]>([])
  const [cardsOn, setCardsOn] = useState<boolean>(cardsWanted)
  // What the middle shows, here rather than in the cabin's page: the cabin writes the plugin's count of the
  // cluster's key (I) presses, and this page flips on one it hadn't seen, keeping the middle across a truck
  // changed (owner 2026-11-29: after a truck change, I stopped flipping it).
  const [mode, setMode] = useState<string>(readMode)
  const toldToggle = useRef<number | null>(null)
  // The map is its own chunk (MapLibre and the cabin's map style): fetched only once the switch is on and there's
  // a route, never by a cluster that just shows the numbers.
  const [NavView, setNavView] = useState<ComponentType<NavMapProps> | null>(null)
  // Counts the polls: the same data read again doesn't change `data`, but the page must still draw again as time
  // passes, so what's older than [`STALE_MS`] goes empty (the app closed, and the game's own cluster shows).
  const [, setTick] = useState(0)
  useEffect(() => {
    const update = () => {
      const next = read()
      setData((now) => (next && now && next.at === now.at ? now : next))
      const nextNav = readNav()
      setNav((now) => (nextNav && now && nextNav.at === now.at ? now : nextNav))
      setTick((tick) => tick + 1)
    }
    // The cabin page writes it in its own window: `storage` fires here, on the same origin.
    const listened = (event: StorageEvent) => {
      if (event.key === null || event.key === KEY || event.key === NAV_KEY) update()
      // The settings changed (the switch under Instrument Cluster) or the mode was kept again: the cards and the
      // middle follow them at once, not at the next truck.
      if (event.key === null || event.key === MODE_KEY || CABIN_KEYS.includes(event.key)) {
        setCardsOn(cardsWanted())
        setMode(readMode())
      }
    }
    window.addEventListener('storage', listened)
    // It may write between the page's load and the listener: read again each second, and drop a stale one.
    const poll = setInterval(update, 1000)
    return () => {
      window.removeEventListener('storage', listened)
      clearInterval(poll)
    }
  }, [])
  // The plugins' cards, once: a plugin installed later needs the app restarted, as its own pages do.
  useEffect(() => {
    let gone = false
    void readCards().then((found) => {
      if (!gone) setCards(found)
    })
    return () => {
      gone = true
    }
  }, [])
  // The cluster's own key (I): the count going up is a press, and the middle turns to the next of what it shows —
  // the map, the song Now Playing, and each plugin's card while the settings have them on (百步 2026-12-07). The
  // first count seen is taken as it is (the page loaded with presses already made); a count that went down is the
  // plugin counting over (the game restarted), taken as it is too, never as presses.
  useEffect(() => {
    const count = data?.toggles
    if (typeof count !== 'number') return
    const told = toldToggle.current
    if (told === null || count < told) {
      toldToggle.current = count
      return
    }
    if (count === told) return
    toldToggle.current = count
    setMode((now) => {
      const steps = cardsOn ? ['nav', 'song', ...cards.map((card) => `plugin:${card.id}`)] : ['nav', 'song']
      const at = steps.indexOf(now)
      const next = steps[(at + 1) % steps.length] ?? 'nav'
      writeMode(next)
      return next
    })
  }, [data, cardsOn, cards])
  // What the middle shows now: a step the list no longer has (its plugin gone, the switch off) is the map again.
  const steps = cardsOn ? ['nav', 'song', ...cards.map((card) => `plugin:${card.id}`)] : ['nav', 'song']
  const current = steps.includes(mode) ? mode : 'nav'
  const card = current.startsWith('plugin:') ? cards.find((one) => `plugin:${one.id}` === current) : undefined
  // The switch on and the truck's place known: the map's chunk, once. A route may still come later (the cabin
  // writes it when one is planned); the map shows the ground and the arrow until then.
  const wanted = Boolean(data?.nav && nav && data?.pos && current === 'nav')
  useEffect(() => {
    if (!wanted || NavView) return
    let gone = false
    void import('./nav').then((module) => {
      if (!gone) setNavView(() => module.NavMap)
    })
    return () => {
      gone = true
    }
  }, [wanted, NavView])
  // A plugin's own page fills the cluster whole: no dials, no map — the page draws what the plugin says there is
  // (its own data, written by the cabin page into the same origin's storage, as `westplay-cluster` is).
  if (card) return <iframe className="plugin-card" src={card.page} title={card.title} />
  if (!data || Date.now() - data.at > STALE_MS) return <div className="empty" />
  // The navigation map fills the middle while the switch is on; without a planned route it still shows the map
  // and the truck's arrow, the route's line drawn only once there is one. The cluster's key (I) has the song shown
  // there instead.
  const song = current === 'song'
  const map = data.nav && nav && data.pos && !song ? nav : null
  return (
    <>
      <Cluster data={data} mode={song ? 'song' : 'nav'} />
      {song && <Now data={data} />}
      {!song && map && NavView && (
        <NavView base={map.base} built={map.built} line={map.line} pos={data.pos!} heading={data.heading ?? 0} />
      )}
    </>
  )
}

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
