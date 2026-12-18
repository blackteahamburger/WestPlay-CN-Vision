import type { GpsReceiver, TruckInfo } from '../../shared/host'
import type { OemStrip, OemStripInsets } from './oem'
import stock from '../../../../crates/shared/screens/stock.json'
import addons from '../../../../crates/shared/screens/addons.json'

const catalog = { ...stock, ...addons }
export type ScreenLayoutId = keyof typeof catalog
export type OemStripId = {
  [Id in ScreenLayoutId]: (typeof catalog)[Id] extends { profile: { insets: OemStripInsets } } ? Id : never
}[ScreenLayoutId]

// JSON imports widen literal strings. Check the profile shape statically,
// then verify strip references against the catalog in the layout tests.
type ProfileData = Omit<ScreenProfile, 'oemStrip'> & { oemStrip: string | null }
interface Layout<Profile extends ProfileData = ScreenProfile> {
  slot: number
  pageHeight: number
  bus?: boolean
  profile?: Profile & { insets?: OemStripInsets }
  models?: Record<string, { profile?: Profile; glass?: object }>
}

// The texture slot belongs to the layout, independent of which file defines it.
const layouts = (catalog satisfies Record<ScreenLayoutId, Layout<ProfileData>>) as Record<ScreenLayoutId, Layout>
export const SCREEN_LAYOUT_IDS = (Object.keys(layouts) as ScreenLayoutId[]).sort((a, b) => layouts[a].slot - layouts[b].slot)

// Each strip is defined once on its own layout. Other profiles can share it.
export const OEM_STRIPS = {} as Record<OemStripId, OemStrip>
for (const id of SCREEN_LAYOUT_IDS) {
  const entry = layouts[id]
  if (!entry.profile?.insets) continue
  const { insets, ...profile } = entry.profile
  OEM_STRIPS[id as OemStripId] = { name: profile.name, insets }
  layouts[id] = { ...entry, profile }
}

// Adaptive receivers have no fixed texture index or page height.
export type ScreenLayout = ScreenLayoutId | 'adaptive'

interface Display {
  truck: TruckInfo | null
  screenLayout: ScreenLayout | null
  gpsReceivers: Record<string, GpsReceiver>
  tabletController?: boolean
}

export function declaredReceiver({ truck, gpsReceivers }: Display): GpsReceiver | undefined {
  if (!truck) return undefined
  const id = modelId(truck)
  return Object.hasOwn(gpsReceivers, id) ? gpsReceivers[id] : undefined
}

export function canHandOver(state: Display): boolean {
  // The original tablet page has no vehicle navigation handover.
  if (state.screenLayout === 'tablet' || state.tabletController) return false
  if (state.screenLayout === 'adaptive') return declaredReceiver(state)?.navigation === true
  return true
}

export function showBrand(state: Display): boolean {
  if (state.tabletController) return false
  if (state.screenLayout !== 'adaptive') return state.screenLayout !== 'tablet'
  const receiver = declaredReceiver(state)
  return !!receiver && receiver.splash !== 'skip'
}

export function receiverLogo(state: Display): string | undefined {
  if (state.screenLayout !== 'adaptive' || state.tabletController) return undefined
  const receiver = declaredReceiver(state)
  return receiver?.splash === 'custom' ? receiver.logo : undefined
}

export function isScreenLayoutId(value: unknown): value is ScreenLayoutId {
  return SCREEN_LAYOUT_IDS.includes(value as ScreenLayoutId)
}

/** Whether the screen is a coach's: the player is in passenger mode. */
export function isBusLayout(layout: ScreenLayout | null): boolean {
  return layout !== null && layout !== 'adaptive' && layouts[layout].bus === true
}

/** The app's frame size: the canvas every screen layout is designed on. */
export const SCREEN_WIDTH = 1280
export const SCREEN_HEIGHT = 720

/**
 * The height the page is laid out at on this layout's screen, its width SCREEN_WIDTH: the shape of the part of
 * the screen its display shows, so the UI fits it rather than being stretched to it (crates/shared `page_height`,
 * which the host lays the page out by; a test keeps the two the same). The page is squeezed into the frame's
 * SCREEN_HEIGHT rows, and the game stretches it back.
 */
export function pageHeight(layout: ScreenLayoutId | null): number {
  return layout === null ? SCREEN_HEIGHT : layouts[layout].pageHeight
}

/** Frame pixels (SCREEN_WIDTH x SCREEN_HEIGHT, as a screen's script and the truck's strip are measured) as the
 * page's on this layout's screen, down the screen: across, they're the same. */
export function pageRows(rows: number, layout: ScreenLayoutId | null): number {
  return (rows * pageHeight(layout)) / SCREEN_HEIGHT
}

/** How WestPlay fits one truck's screen. */
export interface ScreenProfile {
  /** For development notices, e.g. "Scania Smart Dash". */
  name: string
  /** The truck's own strip that stays on screen around CarPlay (Glass style), if any. */
  oemStrip: OemStripId | null
  /**
   * Size of the CarPlay UI. Physically larger screens use less than 1, so icons and text keep a similar
   * real-world size and more fits on screen, like CarPlay on a bigger display (the Home grid gains columns).
   */
  scale: number
  /** How much larger the sidebar's app icons are than every other screen's (1 when not set). */
  sidebarIcons?: number
  /** How large the sidebar's buttons (Home and Dashboard, the truck) are, their symbols with them, against their first
   * size ([`SIDEBAR_BUTTONS`] when not set): each stays as far from the sidebar's bottom at any size. */
  sidebarButtons?: number
  /** How many of the sidebar's app slots fit (three when not set; `sidebarApps`, four at most): a tall screen's
   * has room for the fourth, a short one's for fewer. */
  recents?: number
  /** A short sidebar's spacing (page units), tighter than every other screen's so its apps stay in its middle clear of
   * the clock and the buttons: between the apps (shell.css: 18), the Home symbol from the bottom (58.67), and between
   * the truck and Home buttons' symbols (36). */
  sidebarGaps?: { apps?: number; homeBottom?: number; buttons?: number }
  /**
   * Where WestPlay's button sits while the screen is handed to the truck (its centre, in frame pixels), if
   * the default spot (the CarPlay area's top-left corner) covers part of the truck's own screen.
   */
  returnButton?: { x: number; y: number }
  /**
   * The screen is larger than the image on it, and the game fills the rest, a rim round it, by repeating the
   * image's outermost pixels outwards: keep them this colour (a CSS colour; a cursor in a corner would
   * otherwise light the rim).
   */
  rim?: string
  /**
   * The margin round CarPlay, its sidebar and screens (frame pixels; shell.css's `--edge`, 16 when not set: every
   * screen's, owner 2026-11-03).
   */
  edge?: number
}

const RETURN_BUTTON_MARGIN = 32

/** 72 at 1280 by 720. Keep a usable target on shallow displays, independent
 * of the player's app icon setting and the order of the axes. */
export function returnButtonSize(width: number, height: number): number {
  return Math.max(48, Math.round(Math.min(width, height) / 10))
}

/** The WestPlay button's centre while the screen is handed to the truck, in the page's pixels on `layout`'s
 * screen. `areaLeft`: where CarPlay starts. */
export function returnButtonCentre(
  profile: ScreenProfile,
  areaLeft: number,
  layout: ScreenLayoutId | null,
  size = 72,
  width = SCREEN_WIDTH,
  height = pageHeight(layout),
): { x: number; y: number } {
  const spot = profile.returnButton
  // A profile's spot belongs to the full OEM frame. The ordinary corner
  // belongs to the available area, after the original strip has been reserved.
  if (spot) return { x: (spot.x * width) / SCREEN_WIDTH, y: (spot.y * height) / SCREEN_HEIGHT }
  const offset = (RETURN_BUTTON_MARGIN * size) / 72 + size / 2
  return { x: areaLeft + offset, y: offset }
}

/** The sidebar's buttons on every screen: the tablet's twice their first size (owner 2026-11-11: smaller than a finger
 * could touch), then every screen's (owner 2026-11-12: "too small globally"). At twice, beside a sidebar app of the
 * first size their symbols were as large as it ("fucking huge", owner 2026-11-13): 1.6, as the tablet's to its icons a
 * quarter larger, and about CarPlay's (reference/carplay-photos: its Home symbol half its icons). */
export const SIDEBAR_BUTTONS = 1.6

/** Screens not tuned yet: CarPlay on the whole screen, its layout adapting to the space (responsive). */
export const FALLBACK_PROFILE: ScreenProfile = { name: 'Default', oemStrip: null, scale: 1 }

/** The profile for the screen the game draws WestPlay on (`layout` is null until it has drawn one). */
export function screenProfile(layout: ScreenLayout | null, truck: TruckInfo | null): ScreenProfile {
  if (layout === null || layout === 'adaptive') return FALLBACK_PROFILE
  const { models, profile } = layouts[layout]
  return (truck && models?.[modelId(truck)]?.profile) ?? profile ?? FALLBACK_PROFILE
}

/** `vehicle.scania.s_2016` -> `scania.s_2016` (the SDK reports the id with or without the prefix). */
export function modelId(truck: TruckInfo): string {
  return truck.id.replace(/^vehicle\./, '')
}
