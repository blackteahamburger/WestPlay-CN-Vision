import { afterEach, describe, expect, it, vi } from 'vitest'
import { gameLanguages } from '../../companion/languages'
import { initialKeyboard } from './editing'
import { keyboardLanguage } from './layouts'
import { type Typing, useKeyboard } from './store'

/** A field as TextField makes it: the text it holds, and what was submitted. */
function fakeField(id: string, returnKind: Typing['returnKind'] = 'search') {
  const field = { text: '', submitted: [] as string[] }
  const typing: Typing = {
    id,
    returnKind,
    read: () => field.text,
    write: (text) => {
      field.text = text
    },
    submit: () => field.submitted.push(field.text),
  }
  return { field, typing }
}

afterEach(() => {
  vi.useRealTimers()
  useKeyboard.setState({ field: null, selection: 0, chosen: {}, keys: initialKeyboard('en'), flash: null })
})

describe('useKeyboard', () => {
  it('types into the selected field, and submits and goes away on return', () => {
    const { field, typing } = fakeField('search')
    const keyboard = useKeyboard.getState()
    keyboard.attach(typing)
    keyboard.press({ kind: 'char', char: 'b' })
    keyboard.press({ kind: 'char', char: 'a' })
    keyboard.press({ kind: 'return' })
    expect(field).toEqual({ text: 'ba', submitted: ['ba'] })
    expect(useKeyboard.getState().field).toBeNull()
    // Away: keys do nothing.
    useKeyboard.getState().press({ kind: 'char', char: 'x' })
    expect(field.text).toBe('ba')
  })

  it('goes away when its field leaves, and only then', () => {
    const one = fakeField('one')
    const two = fakeField('two')
    useKeyboard.getState().attach(one.typing)
    useKeyboard.getState().attach(two.typing)
    // The first field leaving the screen doesn't take the keyboard from the second.
    useKeyboard.getState().detach('one')
    expect(useKeyboard.getState().field?.id).toBe('two')
    useKeyboard.getState().detach('two')
    expect(useKeyboard.getState().field).toBeNull()
  })

  it("starts in the game's language, and keeps the one the player switches to", () => {
    useKeyboard.getState().setLanguage('zh')
    useKeyboard.getState().attach(fakeField('a').typing)
    expect(useKeyboard.getState().keys.language).toBe('zh')
    useKeyboard.getState().press({ kind: 'globe' })
    useKeyboard.getState().detach('a')
    useKeyboard.getState().attach(fakeField('b').typing)
    expect(useKeyboard.getState().keys.language).toBe('en')
  })

  it('drops a previous pinyin selection on fallback, including on the same field', () => {
    const { attach, press, setLanguage } = useKeyboard.getState()
    const { typing } = fakeField('a')
    setLanguage('zh')
    attach(typing)
    press({ kind: 'globe' })
    press({ kind: 'globe' })
    expect(useKeyboard.getState().keys.language).toBe('zh')
    setLanguage('en')
    attach(typing)
    expect(useKeyboard.getState().keys).toMatchObject({ language: 'en', own: 'en' })
    attach(fakeField('b').typing)
    expect(useKeyboard.getState().keys.language).toBe('en')
  })

  it('starts on the local keyboard and switches to English and back for every supported layout', () => {
    const { attach, setLanguage, press } = useKeyboard.getState()
    attach(fakeField('search').typing)
    for (const own of new Set(gameLanguages().map(keyboardLanguage))) {
      setLanguage(own)
      expect(useKeyboard.getState().keys).toMatchObject({ own, language: own })
      if (own === 'en') continue
      press({ kind: 'globe' })
      expect(useKeyboard.getState().keys).toMatchObject({ own, language: 'en' })
      press({ kind: 'globe' })
      expect(useKeyboard.getState().keys.language).toBe(own)
    }
  })

  it('remembers each pair separately and keeps the same field selected', () => {
    const { attach, setLanguage, press, typed } = useKeyboard.getState()
    const { field, typing } = fakeField('search')
    setLanguage('zh')
    attach(typing)
    const selection = useKeyboard.getState().selection
    press({ kind: 'globe' })
    setLanguage('de')
    expect(useKeyboard.getState().keys).toMatchObject({ own: 'de', language: 'de' })
    press({ kind: 'shift' })
    press({ kind: 'char', char: 'ä' })
    typed({ text: 'üßÖ' })
    expect(field.text).toBe('ÄüßÖ')
    expect(useKeyboard.getState().flash?.char).toBe('Ö')
    press({ kind: 'layer', to: 'numbers' })
    setLanguage('zh')
    expect(useKeyboard.getState().keys).toMatchObject({ own: 'zh', language: 'en', layer: 'letters', shift: 'off' })
    expect(useKeyboard.getState().flash).toBeNull()
    setLanguage('de')
    expect(useKeyboard.getState().keys.language).toBe('de')
    expect(useKeyboard.getState().selection).toBe(selection)
    attach(fakeField('new').typing)
    expect(useKeyboard.getState().keys.language).toBe('de')
    setLanguage('en')
    expect(useKeyboard.getState().keys).toMatchObject({ own: 'en', language: 'en' })
  })

  it('keeps shift and the layer while the same field is selected again, and resets them for another', () => {
    const { typing } = fakeField('a')
    useKeyboard.getState().attach(typing)
    useKeyboard.getState().press({ kind: 'layer', to: 'numbers' })
    useKeyboard.getState().attach(typing)
    expect(useKeyboard.getState().keys.layer).toBe('numbers')
    useKeyboard.getState().attach(fakeField('b').typing)
    expect(useKeyboard.getState().keys.layer).toBe('letters')
  })

  it('types what the player types on their own keyboard', () => {
    const { field, typing } = fakeField('search')
    useKeyboard.getState().attach(typing)
    const typed = useKeyboard.getState().typed
    typed({ text: 'Kok' })
    expect(useKeyboard.getState().flash?.char).toBe('k')
    typed({ key: 'backspace' })
    typed({ text: 'kkola servis' })
    typed({ key: 'wordBackspace' })
    expect(field.text).toBe('Kokkola ')
    typed({ key: 'enter' })
    expect(field.submitted).toEqual(['Kokkola '])
    // Submitted: the field let go, so the keys are the game's again.
    expect(useKeyboard.getState().selection).toBe(0)
  })

  it('expires physical key bubbles, restarting the deadline even for a repeated letter', () => {
    vi.useFakeTimers()
    const { attach, typed } = useKeyboard.getState()
    attach(fakeField('safari-page').typing)
    typed({ text: 'a' })
    const first = useKeyboard.getState().flash
    expect(first?.char).toBe('a')
    vi.advanceTimersByTime(120)
    typed({ text: 'a' })
    expect(useKeyboard.getState().flash?.id).not.toBe(first?.id)
    vi.advanceTimersByTime(100)
    expect(useKeyboard.getState().flash?.char).toBe('a')
    vi.advanceTimersByTime(200)
    expect(useKeyboard.getState().flash).toBeNull()
  })

  it('clears keyboard feedback on a field or input change and when the keyboard closes', () => {
    vi.useFakeTimers()
    const { attach, typed, press, detach } = useKeyboard.getState()
    attach(fakeField('safari-page').typing)
    typed({ text: 'a' })
    attach(fakeField('address').typing)
    expect(useKeyboard.getState().flash).toBeNull()
    typed({ text: 'b' })
    press({ kind: 'char', char: 'x' })
    expect(useKeyboard.getState().flash).toBeNull()
    typed({ text: 'c' })
    detach('address')
    expect(useKeyboard.getState().flash).toBeNull()
    attach(fakeField('safari-page').typing)
    typed({ text: 'd' })
    typed({ key: 'escape' })
    expect(useKeyboard.getState().flash).toBeNull()
  })

  it('numbers every selection, and lets go of it with Esc', () => {
    const { typing } = fakeField('search')
    useKeyboard.getState().attach(typing)
    const first = useKeyboard.getState().selection
    // The same field selected again (clicked after the truck moved): a new selection.
    useKeyboard.getState().attach(typing)
    expect(useKeyboard.getState().selection).toBeGreaterThan(first)
    useKeyboard.getState().typed({ key: 'escape' })
    expect(useKeyboard.getState()).toMatchObject({ field: null, selection: 0 })
  })
})
