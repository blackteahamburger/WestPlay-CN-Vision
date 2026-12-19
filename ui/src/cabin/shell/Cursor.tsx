import { useEffect, useRef, useState } from 'react'
import { postToHost } from '../../shared/host'
import { useLive } from '../state/store'
import { lightUnder } from './cursorLight'

/** How often the cursor looks at what's under it: as it moves (at most), and while it stays (the page can move
 * under it), ms. */
const LOOK_MOVING = 80
const LOOK_STILL = 250

// The native cursor and this fallback follow the same interaction state. Remote
// touches and hover events never activate the dot by themselves.
export function Cursor() {
  const cursor = useLive((state) => state.cursorPoint)
  const [light, setLight] = useState(false)
  const where = useRef<{ x: number; y: number } | null>(null)
  const byHost = useLive((state) => state.cursorByHost)

  // What's under it, for the host drawing it: said as it changes, and again as the host starts drawing it.
  useEffect(() => {
    if (byHost) postToHost({ type: 'cursorLight', light })
  }, [byHost, light])

  // What's under it, looked at as it moves and while it stays: changed only when two looks in a row say so.
  useEffect(() => {
    let showing = false
    let pending = 0
    let lookedAt = 0
    const look = () => {
      const at = where.current
      if (!at) return
      lookedAt = performance.now()
      const wanted = lightUnder(at.x, at.y, showing)
      if (wanted === null) return
      pending = wanted === showing ? 0 : pending + 1
      if (pending >= 2) {
        showing = wanted
        pending = 0
        setLight(wanted)
      }
    }
    const moved = (event: PointerEvent) => {
      where.current = { x: event.clientX, y: event.clientY }
      if (performance.now() - lookedAt >= LOOK_MOVING) look()
    }
    window.addEventListener('pointermove', moved)
    const timer = setInterval(look, LOOK_STILL)
    return () => {
      window.removeEventListener('pointermove', moved)
      clearInterval(timer)
    }
  }, [])

  if (!cursor || byHost) return null
  return (
    // The outer element only positions; the dot inside shrinks while pressed. (Scaling the positioned
    // element itself would scale its position too, pulling the dot towards the top-left corner.)
    // Its own transition name keeps it live and on top while screens animate (shell/transitions.css).
    <div
      className={`cursor${light ? ' on-light' : ''}`}
      style={{ transform: `translate(${cursor[0]}px, ${cursor[1]}px)`, viewTransitionName: 'cursor' }}
      aria-hidden
    >
      <div className={cursor[2] ? 'cursor-dot pressed' : 'cursor-dot'} />
    </div>
  )
}
