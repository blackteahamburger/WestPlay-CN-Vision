import { pageRows, type OemStripId, type ScreenLayoutId } from './screen'

export { OEM_STRIPS, type OemStripId } from './screen'

/** How much of the screen's left and bottom edge a strip takes (on the 1280x720 canvas). */
export interface OemStripInsets {
  left: number
  bottom: number
}

export interface OemStrip {
  name: string
  insets: OemStripInsets
}

export const NO_INSETS: OemStripInsets = { left: 0, bottom: 0 }

/**
 * How far the CarPlay area reaches into a strip, in frame pixels. The game draws screens into a 1024x512
 * target, so our edge is filtered across about 1.4 frame pixels; ending exactly at the strip would leave a
 * half-transparent line over the stock screen beneath (its map shows through). Reaching 2 px in keeps that
 * soft edge over the strip's own dark border instead.
 */
export const STRIP_OVERLAP = 2

/**
 * A strip's insets in the page's pixels on the given layout's screen: the CarPlay area reaches into the strip by
 * `STRIP_OVERLAP`, down the screen as the page is laid out there (`pageRows`; the frame's rows land on the screen
 * as they are, crates/setup game_mod.rs `patch_gps_script`). Widths are the frame's.
 */
export function frameInsets(insets: OemStripInsets, layout: ScreenLayoutId | null): OemStripInsets {
  const reach = (inset: number) => Math.max(0, inset - STRIP_OVERLAP)
  return { left: reach(insets.left), bottom: pageRows(reach(insets.bottom), layout) }
}

/** `auto` keeps the truck's strip; `off` gives CarPlay the whole screen. */
export type OemMode = 'auto' | 'off'

/** `profileStrip` is the strip of the current screen profile (`null` when the truck has none we know). */
export function resolveOemStrip(mode: OemMode, profileStrip: OemStripId | null): OemStripId | null {
  return mode === 'off' ? null : profileStrip
}
