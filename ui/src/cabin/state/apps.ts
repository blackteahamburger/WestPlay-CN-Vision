import type { AppIconRole } from '../../shared/icons'

/** Every app WestPlay knows, in Home grid order. */
export const APP_IDS = [
  'maps',
  'music',
  'netease',
  'bilibili',
  'qqMusic',
  'spotify',
  'youtube',
  'youtubeMusic',
  'player',
  'safari',
  'radio',
  'phone',
  'messages',
  'calendar',
  // The truck's own condition, from the game's telemetry (apps/vehicle): no site behind it.
  'vehicle',
  // The passenger timetable (apps/timetable): the coach's remaining legs, on a passenger job only.
  'timetable',
  'weather',
  // Douyin and Kugou Music: slots of their own, each its site's own page (apps/web).
  'douyin',
  'kugou',
  'kuwo',
  'settings',
] as const

export type AppId = (typeof APP_IDS)[number]

/** An app: its id and icon (its name is in the cabin's language: state/text.ts). */
export interface AppDefinition {
  id: AppId
  icon: AppIconRole
}

export const APPS: Record<AppId, AppDefinition> = {
  maps: { id: 'maps', icon: 'maps' },
  music: { id: 'music', icon: 'music' },
  netease: { id: 'netease', icon: 'netease' },
  bilibili: { id: 'bilibili', icon: 'bilibili' },
  qqMusic: { id: 'qqMusic', icon: 'qqMusic' },
  spotify: { id: 'spotify', icon: 'spotify' },
  youtube: { id: 'youtube', icon: 'youtube' },
  youtubeMusic: { id: 'youtubeMusic', icon: 'youtubeMusic' },
  player: { id: 'player', icon: 'player' },
  safari: { id: 'safari', icon: 'safari' },
  radio: { id: 'radio', icon: 'radio' },
  phone: { id: 'phone', icon: 'phone' },
  messages: { id: 'messages', icon: 'messages' },
  calendar: { id: 'calendar', icon: 'calendar' },
  vehicle: { id: 'vehicle', icon: 'vehicle' },
  timetable: { id: 'timetable', icon: 'timetable' },
  weather: { id: 'weather', icon: 'weather' },
  douyin: { id: 'douyin', icon: 'douyin' },
  kugou: { id: 'kugou', icon: 'kugou' },
  kuwo: { id: 'kuwo', icon: 'kuwo' },
  settings: { id: 'settings', icon: 'settings' },
}

export function isAppId(value: unknown): value is AppId {
  return typeof value === 'string' && (APP_IDS as readonly string[]).includes(value)
}

// Phone and Messages are on Home (their windows saying they're not ready yet): the rest are built.
// Podcasts (Qingting FM) is gone for good: the Live Radio app (apps/radio, from PR #4 by juner122king)
// took its place — the site it showed was a page of its own, while the radio is the host's own
// (owner 2026-11-18).
const NEXT_RELEASE: ReadonlySet<AppId> = new Set<AppId>(['phone', 'messages'])

/** The apps this release has, in Home grid order. */
export const RELEASED_APP_IDS: readonly AppId[] = APP_IDS.filter((id) => !NEXT_RELEASE.has(id))

/** An app this release has (`isAppId`, less the ones still to come). */
export function isReleasedApp(value: unknown): value is AppId {
  return isAppId(value) && !NEXT_RELEASE.has(value)
}
