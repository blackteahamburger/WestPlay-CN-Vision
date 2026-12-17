import type { Language as CabinLanguage } from '../state/strings'
import { hangulDeleted, hangulTyped } from './hangul'
import { kanaTyped } from './kana'

/**
 * Each supported keyboard has its own letters (German QWERTZ, French AZERTY, Russian ЙЦУКЕН…).
 * All use the same number and symbol layers. Shift shows capitals or an alternate set of letters.
 * Korean letters join into syllables, Japanese romaji turns into kana and Chinese pinyin offers
 * dictionary candidates. Languages without a dedicated keyboard use English QWERTY.
 */

/** A keyboard, by the letters it has. zh is the cabin's own Chinese input method's keyboard (plain QWERTY,
 * the letters compose pinyin — store.ts, pinyin.ts). */
export type Language =
  | 'en'
  | 'tr'
  | 'zh'
  | 'de'
  | 'fr'
  | 'es'
  | 'ca'
  | 'da'
  | 'no'
  | 'sv'
  | 'et'
  | 'cs'
  | 'hu'
  | 'hr'
  | 'sl'
  | 'el'
  | 'ru'
  | 'uk'
  | 'bg'
  | 'mk'
  | 'sr'
  | 'ka'
  | 'ja'
  | 'ko'

interface Letters {
  rows: readonly [string, string, string]
  /** Shift's letters, where they aren't the letters in capitals: key for key. */
  shifted?: readonly [string, string, string]
  /** Capitals by this language's rules. */
  locale: string
  /** What typing a letter does to the text, where it isn't adding it: joining Korean's letters, turning
   * romaji to kana. */
  typed?: (text: string, char: string) => string
  /** What delete does, where it isn't taking the last character away: a Korean letter at a time (`null`: as
   * usual). */
  deleted?: (text: string) => string | null
}

const QWERTY = ['qwertyuiop', 'asdfghjkl', 'zxcvbnm'] as const
const QWERTZ = ['qwertzuiop', 'asdfghjkl', 'yxcvbnm'] as const

const KEYBOARDS: Record<Language, Letters> = {
  en: { rows: QWERTY, locale: 'en-GB' },
  tr: { rows: ['qwertyuıopğü', 'asdfghjklşi', 'zxcvbnmöç'], locale: 'tr-TR' },
  // Chinese types Latin letters here, as pinyin; the input method composes them and offers candidates.
  zh: { rows: QWERTY, locale: 'zh-Hans-CN' },
  de: { rows: ['qwertzuiopü', 'asdfghjklöä', 'yxcvbnm'], locale: 'de-DE' },
  fr: { rows: ['azertyuiop', 'qsdfghjklm', 'wxcvbn'], locale: 'fr-FR' },
  es: { rows: ['qwertyuiop', 'asdfghjklñ', 'zxcvbnm'], locale: 'es-ES' },
  ca: { rows: ['qwertyuiop', 'asdfghjklç', 'zxcvbnm'], locale: 'ca-ES' },
  da: { rows: ['qwertyuiopå', 'asdfghjklæø', 'zxcvbnm'], locale: 'da-DK' },
  no: { rows: ['qwertyuiopå', 'asdfghjkløæ', 'zxcvbnm'], locale: 'nb-NO' },
  sv: { rows: ['qwertyuiopå', 'asdfghjklöä', 'zxcvbnm'], locale: 'sv-SE' },
  et: { rows: ['qwertyuiopüõ', 'asdfghjklöä', 'zxcvbnm'], locale: 'et-EE' },
  cs: { rows: QWERTZ, locale: 'cs-CZ' },
  hu: { rows: ['qwertzuiopőú', 'asdfghjkléáű', 'yxcvbnmöüó'], locale: 'hu-HU' },
  hr: { rows: ['qwertzuiopšđ', 'asdfghjklčćž', 'yxcvbnm'], locale: 'hr-HR' },
  sl: { rows: ['qwertzuiopš', 'asdfghjklčž', 'yxcvbnm'], locale: 'sl-SI' },
  el: { rows: ['ςερτυθιοπ', 'ασδφγηξκλ', 'ζχψωβνμ'], locale: 'el-GR' },
  ru: { rows: ['йцукенгшщзхъ', 'фывапролджэ', 'ячсмитьбюё'], locale: 'ru-RU' },
  uk: { rows: ['йцукенгшщзхї', 'фівапролджє', 'ячсмитьбюґ'], locale: 'uk-UA' },
  bg: { rows: ['явертъуиопшщ', 'асдфгхйклю', 'зьцжбнмч'], locale: 'bg-BG' },
  mk: { rows: ['љњертѕуиопшѓ', 'асдфгхјклчќ', 'зџцвбнмж'], locale: 'mk-MK' },
  sr: { rows: ['љњертзуиопшђ', 'асдфгхјклчћж', 'џцвбнм'], locale: 'sr-Cyrl-RS' },
  ka: {
    rows: ['ქწერტყუიოპ', 'ასდფგჰჯკლ', 'ზხცვბნმ'],
    shifted: ['ქჭეღთყუიოპ', 'აშდფგჰჟკლ', 'ძხჩვბნმ'],
    locale: 'ka-GE',
  },
  ja: { rows: QWERTY, locale: 'ja-JP', typed: kanaTyped },
  ko: {
    rows: ['ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔ', 'ㅁㄴㅇㄹㅎㅗㅓㅏㅣ', 'ㅋㅌㅊㅍㅠㅜㅡ'],
    shifted: ['ㅃㅉㄸㄲㅆㅛㅕㅑㅒㅖ', 'ㅁㄴㅇㄹㅎㅗㅓㅏㅣ', 'ㅋㅌㅊㅍㅠㅜㅡ'],
    locale: 'ko-KR',
    typed: hangulTyped,
    deleted: hangulDeleted,
  },
}

/** Each game language's keyboard (by its code's language, or the whole code where a language has two). */
const BY_LANGUAGE: Record<string, Language> = {
  tr: 'tr',
  de: 'de',
  fr_fr: 'fr',
  es: 'es',
  gl: 'es',
  eu: 'es',
  ca: 'ca',
  da: 'da',
  no: 'no',
  sv: 'sv',
  fi: 'sv',
  et: 'et',
  cs: 'cs',
  sk: 'cs',
  hu: 'hu',
  hr: 'hr',
  sr_sp: 'hr',
  sl: 'sl',
  el: 'el',
  ru: 'ru',
  uk: 'uk',
  bg: 'bg',
  mk: 'mk',
  sr_sr: 'sr',
  ka: 'ka',
  ja: 'ja',
  ko: 'ko',
  // The game's Chinese is the cabin's own input method (pinyin): plain QWERTY, the letters compose pinyin.
  zh_cn: 'zh',
  zh_tw: 'zh',
  zh: 'zh',
}

/** The keyboard for the cabin's language (a game code, `de_de`): its own, or QWERTY (English, Italian, Dutch,
 * Portuguese, Polish, Romanian, the Baltic languages, Canada's French, Vietnamese), or the cabin's Chinese
 * input method (zh, for the game's Chinese). */
export function keyboardLanguage(language: CabinLanguage): Language {
  const code = language.toLowerCase().replaceAll('-', '_')
  const key = Object.hasOwn(BY_LANGUAGE, code) ? code : code.split('_')[0]
  return Object.hasOwn(BY_LANGUAGE, key) ? BY_LANGUAGE[key] : 'en'
}

/** Read the selected locale before missing translations fall back to English. */
export function cabinKeyboard(chosen: string | null, game: string | null): Language {
  return keyboardLanguage(chosen ?? game ?? '')
}

/** Which set of keys shows. */
export type Layer = 'letters' | 'numbers' | 'symbols'

/** What the return key says it does: search for what was typed, go there, or simply finish. */
export type ReturnKind = 'search' | 'go' | 'done'

export type Key =
  | { kind: 'char'; char: string }
  | { kind: 'shift' }
  | { kind: 'delete' }
  /** 123, #+= or ABC: another layer. */
  | { kind: 'layer'; to: Layer }
  /** The other keyboard's letters: the language's own and English's. */
  | { kind: 'globe' }
  | { kind: 'space' }
  | { kind: 'return' }
  /** Puts the keyboard away. */
  | { kind: 'hide' }

const NUMBERS = ['1234567890', '-/:;()€&@"', ".,?!'"]
const SYMBOLS = ['[]{}#%^*+=', '_\\|~<>$£¥•', ".,?!'"]

const chars = (row: string): Key[] => Array.from(row, (char) => ({ kind: 'char', char }))

/** The keys of a layer, row by row: three rows of characters, then the bottom row (the globe only where
 * there's another keyboard to go to). */
export function keyRows(language: Language, layer: Layer, globe = language !== 'en'): Key[][] {
  const rows = layer === 'letters' ? KEYBOARDS[language].rows : layer === 'numbers' ? NUMBERS : SYMBOLS
  const [top, middle, bottom] = rows.map(chars)
  // Left of the third row: shift on letters, the other symbols layer on the others.
  const left: Key =
    layer === 'letters' ? { kind: 'shift' } : { kind: 'layer', to: layer === 'numbers' ? 'symbols' : 'numbers' }
  const switcher: Key = layer === 'letters' ? { kind: 'layer', to: 'numbers' } : { kind: 'layer', to: 'letters' }
  return [
    top,
    middle,
    [left, ...bottom, { kind: 'delete' }],
    [switcher, ...(globe ? [{ kind: 'globe' } as Key] : []), { kind: 'space' }, { kind: 'hide' }, { kind: 'return' }],
  ]
}

/** A letter with shift on, by its keyboard: its own shifted letter, or its capital by the language's rules. */
export function capital(char: string, language: Language): string {
  const { rows, shifted, locale } = KEYBOARDS[language]
  if (shifted) {
    for (let row = 0; row < 3; row++) {
      const at = Array.from(rows[row]).indexOf(char)
      if (at >= 0) return Array.from(shifted[row])[at]
    }
  }
  return char.toLocaleUpperCase(locale)
}

/** The globe key toggles between the cabin's keyboard (including Chinese pinyin) and English. */
export function otherLanguage(language: Language, own: Language): Language {
  return language === own ? 'en' : own
}

/** The text after typing `char` on `language`'s keyboard. */
export function typedWith(language: Language, text: string, char: string): string {
  const typed = KEYBOARDS[language].typed
  return typed ? typed(text, char) : text + char
}

/** The text after delete on `language`'s keyboard, or `null` where delete takes the last character away. */
export function deletedWith(language: Language, text: string): string | null {
  return KEYBOARDS[language].deleted?.(text) ?? null
}
