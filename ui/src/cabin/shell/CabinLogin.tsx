import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { CabinLoginState, SafariDialog } from '../../shared/host'
import { followArea } from '../apps/youtube/youtube'
import { TextField } from '../keyboard/TextField'
import { KeysGlyph } from '../keyboard/glyphs'
import { useKeyboard } from '../keyboard/store'
import { reversing } from '../reverse/reverse'
import { useCabin, useLive } from '../state/store'
import { useText } from '../state/text'
import { loginCommand, loginField, useLogin } from './login'
import './login.css'

export function CabinLogin({ state }: { state: CabinLoginState }) {
  const text = useText()
  const { id, host, app, field, failed, loading, dialog } = state
  const web = useRef<HTMLDivElement>(null)
  const input = useMemo(() => loginField(id), [id])
  const typing = useKeyboard((s) => s.field?.id === input.id)
  const handedOver = useCabin((s) => s.truckScreen)
  const reverse = useLive(reversing)
  const visible = !handedOver && !reverse && !dialog && !failed
  const reload = () => loginCommand(id, { action: 'reload' })
  const close = () => loginCommand(id, { action: 'close' })

  useEffect(() => {
    const keyboard = useKeyboard.getState()
    if (keyboard.field) keyboard.detach(keyboard.field.id)
    return useCabin.subscribe((next, before) => {
      if (next.navigation.route !== before.navigation.route || next.screenSession !== before.screenSession) {
        loginCommand(id, { action: 'close' })
      }
    })
  }, [id])
  useEffect(() => {
    if (!visible || !field) return
    useKeyboard.getState().attach(input)
    return () => useKeyboard.getState().detach(input.id)
  }, [field, input, visible])

  useLayoutEffect(() => {
    const page = web.current
    if (!visible || !page) {
      loginCommand(id, { action: 'hide' })
      useLogin.setState({ hole: null })
      return
    }
    const place = () => {
      if (useLogin.getState().state?.id !== id) return
      const cab = page.closest('.carplay')?.getBoundingClientRect()
      const box = page.getBoundingClientRect()
      if (!cab || box.width < 1 || box.height < 1) {
        loginCommand(id, { action: 'hide' })
        useLogin.setState({ hole: null })
        return
      }
      const scale = window.devicePixelRatio
      const area = {
        x: Math.round(box.left * scale),
        y: Math.round(box.top * scale),
        width: Math.round(box.width * scale),
        height: Math.round(box.height * scale),
      }
      useLogin.setState({ hole: { x: box.left - cab.left, y: box.top - cab.top, width: box.width, height: box.height, radius: 0 } })
      loginCommand(id, { action: 'show', area })
    }
    return followArea(place, page)
  }, [id, visible])

  const title = text.apps[app]
  return (
    <section className="cabin-login" role="dialog" aria-modal="true" aria-label={title}>
      <header>
        <button type="button" aria-label={text.webApp.back} disabled={!state.back || !!dialog}
          onClick={() => loginCommand(id, { action: 'back' })}>
          <Icon path="m15 5-7 7 7 7" />
        </button>
        <strong>{title}</strong>
        <span dir="ltr">{host || (loading && text.webApp.loading)}</span>
        {field && !typing && (
          <button type="button" onClick={() => useKeyboard.getState().attach(input)}>
            <KeysGlyph />
          </button>
        )}
        <button type="button" aria-label={text.webApp.reload} disabled={!!dialog} onClick={reload}>
          <Icon path="M20 11a8 8 0 1 0-1 5M20 5v6h-6" />
        </button>
        <button type="button" aria-label={text.safari.cancel} onClick={close}>
          <Icon path="m6 6 12 12M18 6 6 18" />
        </button>
      </header>
      {dialog ? (
        <LoginDialog id={id} dialog={dialog} />
      ) : failed ? (
        <div className="login-notice">
          <p>{text.safari.cantOpen}</p>
          <button type="button" onClick={reload}>{text.safari.tryAgain}</button>
        </div>
      ) : (
        <div ref={web} className="login-page" aria-busy={loading} />
      )}
    </section>
  )
}

function Icon({ path }: { path: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.3" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d={path} />
    </svg>
  )
}

function LoginDialog({ id, dialog }: { id: number; dialog: SafariDialog }) {
  const text = useText()
  const [typed, setTyped] = useState(dialog.text ?? '')
  const answer = (accept: boolean) =>
    loginCommand(id, { action: 'answer', accept, text: accept && dialog.kind === 'prompt' ? typed : undefined })
  return (
    <div className="login-notice">
      <p>{dialog.message}</p>
      {dialog.kind === 'prompt' && (
        <TextField id="login-prompt" value={typed} onChange={setTyped} onSubmit={() => answer(true)} hint="" label={dialog.message} autoSelect />
      )}
      <div>
        {dialog.kind !== 'alert' && <button type="button" onClick={() => answer(false)}>{text.safari.cancel}</button>}
        <button type="button" onClick={() => answer(true)}>{text.safari.ok}</button>
      </div>
    </div>
  )
}
