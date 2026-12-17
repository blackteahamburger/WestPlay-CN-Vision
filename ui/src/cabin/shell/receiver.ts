import { useSyncExternalStore } from 'react'
import { useLive } from '../state/store'

function subscribe(notify: () => void) {
  window.addEventListener('resize', notify)
  return () => window.removeEventListener('resize', notify)
}

function orientation() {
  return window.innerWidth < window.innerHeight ? 'portrait' : 'landscape'
}

// Rotation can resize the page without changing the host's layout ID.
export function useReceiverSize() {
  const adaptive = useLive((state) => state.screenLayout === 'adaptive')
  const direction = useSyncExternalStore(subscribe, orientation)
  return adaptive ? direction : null
}
