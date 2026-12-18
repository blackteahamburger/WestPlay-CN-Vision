import { create } from 'zustand'
import { postToHost, type CabinLoginCommand, type CabinLoginState } from '../../shared/host'
import type { Hole } from '../apps/youtube/youtube'
import type { Typing } from '../keyboard/store'

export const useLogin = create<{ state: CabinLoginState | null; hole: Hole | null }>(() => ({
  state: null,
  hole: null,
}))

export function receiveLogin(state: CabinLoginState | null) {
  const previous = useLogin.getState().state
  if (previous?.id !== state?.id || state?.dialog || state?.failed) useLogin.setState({ state, hole: null })
  else useLogin.setState({ state })
}

export function loginCommand(id: number, command: CabinLoginCommand) {
  if (useLogin.getState().state?.id === id) postToHost({ type: 'cabinLogin', id, command })
}

/** The page owns its text and caret. One placeholder lets the existing keyboard express a deletion. */
export function loginField(id: number): Typing {
  const insert = (text: string) => loginCommand(id, { action: 'type', text })
  return {
    id: `login-${id}`,
    private: true,
    returnKind: 'go',
    read: () => '•',
    write: (next) => {
      if (!next) loginCommand(id, { action: 'key', key: 'backspace' })
      else insert(next.slice(1))
    },
    insert,
    submit: () => loginCommand(id, { action: 'key', key: 'enter' }),
  }
}
