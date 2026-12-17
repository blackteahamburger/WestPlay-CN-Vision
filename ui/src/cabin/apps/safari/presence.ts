import { useEffect, useState } from 'react'

/**
 * Something that animates in and out (a menu, a sheet, Safari's tab overview): `'in'` while it's open, `'out'` for
 * `ms` after it closes (its closing animation, still on screen), then `null` (gone).
 */
export function usePresence(open: boolean, ms: number): 'in' | 'out' | null {
  // Retain the same element on the very first closed render so the exit animation has a starting point.
  const [mounted, setMounted] = useState(open)
  if (open && !mounted) setMounted(true)
  useEffect(() => {
    if (open || !mounted) return
    const timer = setTimeout(() => setMounted(false), ms)
    return () => clearTimeout(timer)
  }, [open, mounted, ms])
  return open ? 'in' : mounted ? 'out' : null
}

/** The last value something showed while it had one, kept for its closing animation (a dialog's text as it goes). */
export function useLast<T>(value: T | null): T | null {
  const [last, setLast] = useState(() => value)
  if (value !== null && !Object.is(value, last)) setLast(() => value)
  return value ?? last
}
