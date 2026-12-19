import { describe, expect, it } from 'vitest'
import { placeLabel } from './labels'

const viewport = { width: 640, height: 306 }
const truck = { x: 320, y: 196, width: 26, height: 26 }
const city = { x: 320, y: 196, width: 92, height: 26 }

describe('cluster city labels', () => {
  it('leaves the truck visible in a city and checks the shifted position against nearer names', () => {
    const above = { ...city, y: 164 }
    expect(placeLabel(city, viewport, truck, [])).toEqual(above)
    expect(placeLabel(city, viewport, truck, [above])).toBeNull()
  })

  it('uses the measured width of each name, including fallback glyphs', () => {
    const first = { ...city, x: 190, y: 90 }
    const next = { ...city, x: 282, y: 90 }
    expect(placeLabel(next, viewport, truck, [first])).toBeNull()
    expect(placeLabel({ ...next, width: 42 }, viewport, truck, [first])).not.toBeNull()
  })

  it('keeps both ends out of the map fade', () => {
    for (const [x, y] of [
      [54, 90],
      [590, 90],
      [320, 22],
      [320, 280],
    ]) {
      expect(placeLabel({ ...city, x, y }, viewport, truck, [])).toBeNull()
    }
  })
})
