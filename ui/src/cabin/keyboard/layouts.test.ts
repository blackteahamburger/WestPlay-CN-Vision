import { describe, expect, it } from 'vitest'
import { cabinKeyboard, keyboardLanguage, otherLanguage } from './layouts'

describe('the globe key', () => {
  it('switches directly between pinyin and English for both Chinese locales', () => {
    expect(keyboardLanguage('zh_cn')).toBe('zh')
    expect(keyboardLanguage('zh_tw')).toBe('zh')
    expect(otherLanguage('zh', 'zh')).toBe('en')
    expect(otherLanguage('en', 'zh')).toBe('zh')
  })

  it('toggles every other language between its own keyboard and English', () => {
    expect(otherLanguage('de', 'de')).toBe('en')
    expect(otherLanguage('en', 'de')).toBe('de')
  })

  it('honours the selected WestPlay locale and follows the game only in automatic mode', () => {
    expect(cabinKeyboard('zh_cn', 'ru_ru')).toBe('zh')
    expect(cabinKeyboard('zh_tw', 'en_us')).toBe('zh')
    expect(cabinKeyboard('de_de', 'zh_cn')).toBe('de')
    expect(cabinKeyboard('en_us', 'fr_fr')).toBe('en')
    expect(cabinKeyboard(null, 'zh-CN')).toBe('zh')
    expect(cabinKeyboard(null, 'ja_jp')).toBe('ja')
    for (const code of ['it_it', 'fr_ca', 'en_gb', 'unknown', 'constructor', null]) {
      expect(cabinKeyboard(null, code)).toBe('en')
    }
  })

  it('preserves the supported layouts even when translations fall back to English', () => {
    for (const [code, local] of Object.entries({
      de_de: 'de',
      fr_fr: 'fr',
      es_es: 'es',
      ca_es: 'ca',
      da_dk: 'da',
      no_no: 'no',
      sv_se: 'sv',
      tr_tr: 'tr',
      et_ee: 'et',
      cs_cz: 'cs',
      hu_hu: 'hu',
      hr_hr: 'hr',
      sl_si: 'sl',
      el_gr: 'el',
      ru_ru: 'ru',
      uk_ua: 'uk',
      bg_bg: 'bg',
      mk_mk: 'mk',
      sr_sr: 'sr',
      ka_ge: 'ka',
      ja_jp: 'ja',
      ko_kr: 'ko',
      sr_sp: 'hr',
      fi_fi: 'sv',
      sk_sk: 'cs',
      eu_es: 'es',
      gl_es: 'es',
    })) {
      const own = cabinKeyboard(code, 'zh_cn')
      expect(own, code).toBe(local)
      expect(cabinKeyboard(null, code)).toBe(own)
      expect(keyboardLanguage(code.toUpperCase())).toBe(own)
      expect(keyboardLanguage(code.replace('_', '-'))).toBe(own)
      expect(otherLanguage(own, own)).toBe('en')
      expect(otherLanguage('en', own)).toBe(own)
    }
  })
})
