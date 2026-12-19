export interface LabelBox {
  x: number
  y: number
  width: number
  height: number
}

/** Centres in CSS pixels. The map fades at its edges and the truck stays at a fixed point. */
export function placeLabel(
  box: LabelBox,
  viewport: { width: number; height: number },
  truck: LabelBox,
  placed: readonly LabelBox[],
): LabelBox | null {
  const touches = (a: LabelBox, b: LabelBox) =>
    Math.abs(a.x - b.x) * 2 < a.width + b.width + 12 && Math.abs(a.y - b.y) * 2 < a.height + b.height + 10
  // A city at the truck's location should still be named, just above its arrow.
  const label = touches(box, truck) ? { ...box, y: truck.y - (truck.height + box.height) / 2 - 6 } : box
  if (
    label.x - label.width / 2 < 24 ||
    label.x + label.width / 2 > viewport.width - 24 ||
    label.y - label.height / 2 < 14 ||
    label.y + label.height / 2 > viewport.height - 14 ||
    placed.some((other) => touches(label, other))
  )
    return null
  return label
}
