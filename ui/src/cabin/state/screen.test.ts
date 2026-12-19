import { describe, expect, it } from 'vitest'
import stock from '../../../../crates/shared/screens/stock.json'
import addons from '../../../../crates/shared/screens/addons.json'
import { OEM_STRIPS } from './oem'
import type { TruckInfo } from '../../shared/host'
import {
  canHandOver,
  FALLBACK_PROFILE,
  isBusLayout,
  returnButtonCentre,
  returnButtonSize,
  isScreenLayoutId,
  showBrand,
  receiverLogo,
  pageHeight,
  pageRows,
  SCREEN_HEIGHT,
  SCREEN_WIDTH,
  SCREEN_LAYOUT_IDS,
  screenProfile,
} from './screen'

function truck(brandId: string, id: string): TruckInfo {
  return { brandId, brand: brandId.toUpperCase(), id, name: '' }
}

const scaniaS = truck('scania', 'vehicle.scania.s_2016')
const dafXg = truck('daf', 'vehicle.daf.2021')

describe('screenProfile', () => {
  it('picks the profile by the layout the game draws, not by the truck alone', () => {
    // The same Scania S has a different screen with the Smart Dash interior than with the classic one.
    expect(screenProfile('scania-2025', scaniaS).oemStrip).toBe('scania-2025')
    // Its Smart Dash Advanced: the same strip, everything smaller on the larger screen.
    expect(screenProfile('scania-2025-advanced', scaniaS)).toMatchObject({
      oemStrip: 'scania-2025',
      scale: 0.78,
    })
    expect(screenProfile('scania-2025', scaniaS).scale).toBe(0.9)
    // Its 7" screen: tuned larger (a small screen), while another truck on the stock screen isn't tuned.
    expect(screenProfile('generic', scaniaS).scale).toBe(1.7)
    expect(screenProfile('generic', truck('mercedes', 'vehicle.mercedes.actros'))).toBe(FALLBACK_PROFILE)
    expect(screenProfile('daf-2021', dafXg).oemStrip).toBe('daf-2021')
  })

  it('accepts model ids with or without the vehicle prefix', () => {
    expect(screenProfile('daf-2021', truck('daf', 'daf.2021'))).toBe(screenProfile('daf-2021', dafXg))
  })

  it('falls back for screens not tuned yet, and before any screen was drawn', () => {
    expect(screenProfile('renault-t-2024', truck('renault', 'vehicle.renault.t_2024'))).toBe(FALLBACK_PROFILE)
    expect(screenProfile(null, dafXg)).toBe(FALLBACK_PROFILE)
    expect(screenProfile('daf-2021', null).oemStrip).toBe('daf-2021')
  })
})

it('keeps model-specific profiles local to their layout', () => {
  for (const id of ['scania.s_2016', 'vehicle.scania.r_2016']) {
    expect(screenProfile('generic', truck('scania', id))).toEqual({
      name: 'Scania 7"',
      oemStrip: null,
      scale: 1.7,
      edge: 10,
    })
  }
  // This vehicle shares the GPS script but never used the smaller display.
  expect(screenProfile('generic', truck('scania', 'scania.s_2024e'))).toBe(FALLBACK_PROFILE)
  expect(screenProfile('generic', null)).toBe(FALLBACK_PROFILE)
  expect(screenProfile('ob-gps', scaniaS)).toBe(FALLBACK_PROFILE)
  expect(screenProfile('ob-gps', truck('setra', 'vehicle.setra516hd')).name).toBe('Setra S 516 HD/2')
  expect(screenProfile('ob-gps', truck('setra', 'setradt531')).name).toBe('Setra S 531 DT')
  expect(screenProfile('ob-gps', truck('man', 'manlions')).name).toBe("MAN Lion's Coach")
  expect(screenProfile('ob-gps', truck('mercedes', 't16shd')).name).toBe('Mercedes-Benz Travego 16 SHD')
})

it('preserves shared OEM strips and the original controls', () => {
  expect(OEM_STRIPS).toEqual({
    'daf-2021': { name: 'DAF 2021', insets: { left: 0, bottom: 106 } },
    'scania-2025': { name: 'Scania Smart Dash', insets: { left: 96, bottom: 80 } },
  })
  expect(screenProfile('daf-2021', null).sidebarGaps).toEqual({ apps: 10, homeBottom: 40, buttons: 18 })
  expect(screenProfile('tablet', null)).toMatchObject({ sidebarIcons: 1.25, sidebarButtons: 2 })
  expect(screenProfile('scania-2025-advanced', null)).toMatchObject({ recents: 4, rim: '#0d0f13' })
})

describe('isScreenLayoutId', () => {
  it('accepts the layouts the plugin reports and nothing else', () => {
    expect(isScreenLayoutId('scania-2025')).toBe(true)
    expect(isScreenLayoutId('volvo-2030')).toBe(false)
    expect(isScreenLayoutId(null)).toBe(false)
  })
})

it('combines both catalogs in texture slot order with no duplicate layout or slot', () => {
  const catalog = { ...stock, ...addons }
  expect(SCREEN_LAYOUT_IDS).toHaveLength(Object.keys(stock).length + Object.keys(addons).length)
  let previous = -1
  for (const id of SCREEN_LAYOUT_IDS) {
    expect(catalog[id].slot, id).toBeGreaterThan(previous)
    previous = catalog[id].slot
    expect(pageHeight(id), id).toBe(catalog[id].pageHeight)
  }
  expect(SCREEN_LAYOUT_IDS.filter(isBusLayout)).toEqual(['ob-gps', 'scania-touring', 'man-lions-24', 'volvo-9700-dd'])
  expect(isBusLayout('adaptive')).toBe(false)
})

it('validates every bundled layout and model profile, including shared strip references', () => {
  const catalog = { ...stock, ...addons }
  for (const id of SCREEN_LAYOUT_IDS) {
    const entry = catalog[id]
    const models = 'models' in entry ? Object.keys(entry.models) : []
    for (const model of [null, ...models]) {
      const profile = screenProfile(id, model ? truck('', model) : null)
      const source = model ? [id, model].join('/') : id
      expect(profile.name.trim(), source).not.toBe('')
      expect(Number.isFinite(profile.scale) && profile.scale > 0, source).toBe(true)
      if (profile.oemStrip !== null) expect(Object.hasOwn(OEM_STRIPS, profile.oemStrip), source).toBe(true)
      if (profile.returnButton) {
        expect(profile.returnButton.x >= 0 && profile.returnButton.x < SCREEN_WIDTH, source).toBe(true)
        expect(profile.returnButton.y >= 0 && profile.returnButton.y < SCREEN_HEIGHT, source).toBe(true)
      }
    }
  }
})

it('keeps adaptive receivers outside the fixed texture table', () => {
  expect(isScreenLayoutId('adaptive')).toBe(false)
  expect(screenProfile('adaptive', scaniaS)).toBe(FALLBACK_PROFILE)
})

describe('pageHeight', () => {
  it('keeps the frame height until the layout is known', () => {
    expect(pageHeight(null)).toBe(720)
  })

  it('turns frame rows into the page rows that show where they do', () => {
    // The Smart Dash's display, 1.633:1: the page 784 tall, its rows 720/784 of a frame row each.
    expect(pageRows(720, 'scania-2025')).toBe(784)
    expect(pageRows(90, 'scania-2025')).toBe(98)
    expect(pageRows(106, 'daf-2021')).toBe(106)
  })
})

describe('returnButtonCentre', () => {
  it('resizes the target with the usable short edge and preserves both kinds of anchor', () => {
    expect(returnButtonSize(1280, 720)).toBe(72)
    expect(returnButtonSize(600, 1280)).toBe(60)
    expect(returnButtonSize(1280, 600)).toBe(60)
    expect(returnButtonSize(1280, 1280)).toBe(128)
    expect(returnButtonSize(2400, 320)).toBe(48)
    for (const size of [48, 60, 72, 128]) {
      const base = returnButtonCentre(FALLBACK_PROFILE, 94, 'daf-2021', size)
      expect(base.x - size / 2).toBeCloseTo(94 + (32 * size) / 72)
      expect(base.y - size / 2).toBeCloseTo((32 * size) / 72)
      for (const id of ['scania-2025', 'scania-2025-advanced'] as const) {
        const centre = returnButtonCentre(screenProfile(id, scaniaS), 94, id, size)
        expect(centre.x).toBe(148)
        expect(centre.y).toBeCloseTo(pageRows(308, id))
        const scaled = returnButtonCentre(screenProfile(id, scaniaS), 94, id, size, 1920, 1080)
        expect(scaled).toEqual({ x: 222, y: 462 })
      }
    }
  })

  it("sits in the CarPlay area's top-left corner, or where the screen's profile puts it", () => {
    expect(returnButtonCentre(FALLBACK_PROFILE, 0, null)).toEqual({ x: 68, y: 68 })
    expect(returnButtonCentre(FALLBACK_PROFILE, 94, 'daf-2021')).toEqual({ x: 162, y: 68 })
    // The Smart Dash's spot (frame pixels, between the stock map's buttons) where it shows on its taller page.
    const smartDash = returnButtonCentre(screenProfile('scania-2025', scaniaS), 94, 'scania-2025')
    expect(smartDash.x).toBe(148)
    expect(smartDash.y).toBeCloseTo((308 * 784) / 720)
    // Only the Scania's screen has a rim the image's edge colours: its dash's own dark grey.
    expect(screenProfile('scania-2025', scaniaS).rim).toBe('#0d0f13')
    expect(screenProfile('daf-2021', null).rim).toBeUndefined()
  })
})

describe('receiver declarations', () => {
  const car = truck('example', 'vehicle.example.car')
  const custom = { navigation: true, splash: 'custom', logo: 'YWJj' } as const
  const gpsReceivers = { 'example.car': custom }

  it('offers navigation on fixed vehicle screens but not the standalone tablet', () => {
    for (const screenLayout of SCREEN_LAYOUT_IDS) {
      const state = { truck: car, gpsReceivers, screenLayout }
      expect(canHandOver(state)).toBe(screenLayout !== 'tablet')
      expect(showBrand(state)).toBe(screenLayout !== 'tablet')
      expect(receiverLogo(state)).toBeUndefined()
    }
  })

  it('keeps the original tablet controls on fitted phone and tablet layouts', () => {
    for (const profiles of [{}, gpsReceivers]) {
      const state = { truck: car, gpsReceivers: profiles, tabletController: true }
      expect(canHandOver({ ...state, screenLayout: 'tablet' })).toBe(false)
      const fitted = { ...state, screenLayout: 'adaptive' } as const
      expect(canHandOver(fitted)).toBe(false)
      expect(showBrand(fitted)).toBe(false)
      expect(receiverLogo(fitted)).toBeUndefined()
    }
    expect(canHandOver({ truck: car, gpsReceivers, screenLayout: 'tablet', tabletController: false })).toBe(false)
  })

  it('keeps an undeclared adaptive screen without a navigation layer', () => {
    for (const truck of [null, scaniaS, dafXg]) {
      const state = { truck, gpsReceivers, screenLayout: 'adaptive' } as const
      expect(canHandOver(state)).toBe(false)
      expect(showBrand(state)).toBe(false)
      expect(receiverLogo(state)).toBeUndefined()
    }
  })

  it('decides navigation and splash independently for the active model', () => {
    for (const splash of ['default', 'skip', 'custom'] as const) {
      for (const navigation of [false, true]) {
        const state = {
          truck: truck('example', 'example.car'),
          gpsReceivers: { 'example.car': { ...custom, splash, navigation } },
          screenLayout: 'adaptive',
        } as const
        expect(canHandOver(state)).toBe(navigation)
        expect(showBrand(state)).toBe(splash !== 'skip')
        expect(receiverLogo(state)).toBe(splash === 'custom' ? custom.logo : undefined)
      }
    }
  })
})
