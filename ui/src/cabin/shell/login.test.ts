import { afterEach, describe, expect, it, vi } from 'vitest'
import type { CabinLoginState } from '../../shared/host'
import { useKeyboard } from '../keyboard/store'
import { loginCommand, loginField, receiveLogin, useLogin } from './login'

const first: CabinLoginState = {
  id: 42,
  app: 'kuwo',
  host: 'www.kuwo.cn',
  back: false,
  loading: false,
  failed: false,
  field: true,
  dialog: null,
}

function bridge() {
  const postMessage = vi.fn()
  vi.stubGlobal('window', { chrome: { webview: { postMessage } } })
  receiveLogin(first)
  return postMessage
}

afterEach(() => {
  useKeyboard.getState().detach('login-42')
  receiveLogin(null)
  vi.unstubAllGlobals()
})

describe('cabin login', () => {
  it('forwards editing keys without retaining text, previewing keys or composing credentials', () => {
    const post = bridge()
    const keyboard = useKeyboard.getState()
    const input = loginField(first.id)
    keyboard.setLanguage('zh')
    keyboard.attach(input)
    keyboard.typed({ text: 'abc' })
    keyboard.press({ kind: 'delete' })
    keyboard.press({ kind: 'char', char: 'x' })
    keyboard.typed({ key: 'enter' })
    expect(post.mock.calls.map(([message]) => message.command).filter(Boolean)).toEqual([
      { action: 'type', text: 'abc' },
      { action: 'key', key: 'backspace' },
      { action: 'type', text: 'x' },
      { action: 'key', key: 'enter' },
    ])
    expect(input.read()).toBe('•')
    expect(useKeyboard.getState()).toMatchObject({ field: null, flash: null, composing: '' })
  })

  it('drops delayed input and close requests after switching sessions', () => {
    const post = bridge()
    const field = loginField(first.id)
    receiveLogin({ ...first, id: 43 })
    field.write('•x')
    field.submit()
    loginCommand(first.id, { action: 'close' })
    expect(post).not.toHaveBeenCalled()
    loginCommand(43, { action: 'back' })
    expect(post).toHaveBeenCalledWith({ type: 'cabinLogin', id: 43, command: { action: 'back' } })
  })

  it('removes the transparent area for a dialog, an error or closing the page', () => {
    bridge()
    const hole = { x: 10, y: 30, width: 600, height: 400, radius: 0 }
    for (const state of [{ ...first, dialog: { kind: 'alert' as const, message: 'test' } }, { ...first, failed: true }, null]) {
      useLogin.setState({ hole })
      receiveLogin(state)
      expect(useLogin.getState().hole).toBeNull()
    }
  })
})
