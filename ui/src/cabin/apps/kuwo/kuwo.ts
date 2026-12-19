import { create } from 'zustand'
import type { MediaSource } from '../../../shared/media'
import { followLayerPort, layerBase } from '../netease/layer'
import { parseLrc, type Words } from '../netease/lyrics'
import { attachSpatial } from './spatial'

/**
 * Kuwo Music's app state: the pages, what plays, the words, and the account.
 *
 * Kuwo is asked the way KuGou and NetEase are (`netease_layer/kuwo.py`, the same process the cabin's other
 * music apps use): the page asks the layer over the loopback, the layer asks Kuwo, and the sound is a plain
 * `Audio` element fed a song's address — the layer's own stream route, because Kuwo's CDN is plain `http`
 * and this page is a secure one.
 *
 * The quality is the layer's own ladder (无损 for a signed-in account where the song has it, then 320k,
 * then 128k, then AAC): the page never asks for a bitrate, it plays what the best answer was and shows it.
 */

// --- what the layer answers ------------------------------------------------------------------

export interface Song {
  id: string
  name: string
  artists: string[]
  album: string
  albumId: string
  picture: string
  /** Seconds. */
  duration: number
  /** The service keeps it for its paid listeners. */
  vip: boolean
  /** The service has a lossless file of it. */
  lossless: boolean
}

export interface Playlist {
  id: string
  kind: 'playlist'
  name: string
  picture: string
  description: string
  trackCount: number
  creator: string
  plays: number
  tag: string
}

/** The account: no sign-in, or the one the site signed in (kept by the layer across runs). */
export interface Account {
  signedIn: boolean
  nickname: string
  avatar: string
  userId: number
}

interface SongsAnswer {
  songs: Song[]
  total?: number
  more?: boolean
}

const TIMEOUT = 30000

class LayerError extends Error {}

async function ask<T>(route: string): Promise<T> {
  let answer: Response
  try {
    answer = await fetch(layerBase() + route, { signal: AbortSignal.timeout(TIMEOUT) })
  } catch {
    throw new LayerError('the layer didn’t answer')
  }
  if (!answer.ok) throw new LayerError(`${route}: ${answer.status}`)
  return (await answer.json()) as T
}

export const searchSongs = (words: string, page = 1) =>
  ask<SongsAnswer>(`/kuwo/search?q=${encodeURIComponent(words)}&page=${page}&size=20`)
export const playlists = (page = 1) => ask<{ playlists: Playlist[]; more: boolean }>(`/kuwo/home?page=${page}&size=12`)
export const playlistSongs = (id: string, page = 1) =>
  ask<SongsAnswer & { name: string }>(`/kuwo/playlist?id=${encodeURIComponent(id)}&page=${page}&size=30`)
export const songUrl = (song: Song) =>
  ask<{ url: string; direct: string; quality: string; code: number; reason?: string }>(
    `/kuwo/url?id=${encodeURIComponent(song.id)}`,
  )
export const songLyric = (song: Song) =>
  ask<{ lrc: string; translation: string; from?: string }>(
    `/kuwo/lyric?id=${encodeURIComponent(song.id)}&duration=${song.duration}` +
      `&name=${encodeURIComponent(song.name)}&artist=${encodeURIComponent((song.artists || []).join(' / '))}`,
  )
/** The song's record (its cover above all): search answers often come without one. */
export const songRecord = (id: string) => ask<Song>(`/kuwo/song?id=${encodeURIComponent(id)}`)

// --- 贴歌单链接：Windows 自己那个窗口（`netease_layer/kuwo.py` 的 `/kuwo/import/*`）---------------------

/** 让这一层起一个 Windows 对话框贴链接（车机里粘贴不方便，玩家要的是系统窗口）。`ok:false` = 用不了。 */
export const importWindowOpen = () => ask<{ ok: boolean; error?: string }>('/kuwo/import/window')
/** 那个窗口押在这一层的这一格：等着贴 / 正在取歌 / 取好了（连歌一起给）。 */
export const importPendingNow = () =>
  ask<{ state: 'idle' | 'waiting' | 'working' | 'done'; name: string; songs: Song[]; total: number; error: string }>(
    '/kuwo/import/pending',
  )
export const importCancelNow = () => ask<{ ok: boolean }>('/kuwo/import/cancel')

export const accountInfo = () => ask<{ ok: boolean; account: Account }>('/kuwo/health')
export const signOut = () => ask<{ ok: boolean }>('/kuwo/signout')

// --- the pages ---------------------------------------------------------------------------------

/** A page over the tab's own; 推荐 is the tab's own. */
export type View =
  | { kind: 'home' }
  | { kind: 'recent' }
  | { kind: 'favs' }
  | { kind: 'results'; query: string }
  | { kind: 'playlist'; id: string; name: string; picture: string; creator: string }

/** A list of songs a page shows: what it is and where its next page comes from. */
export interface TrackList {
  songs: Song[]
  more: boolean
  page: number
  loading: boolean
  name: string
  picture: string
}

export type SoundState = 'idle' | 'loading' | 'playing' | 'blocked' | 'failed'

/** What plays: the songs, which of them, and how far. */
export interface Playback {
  tracks: Song[]
  index: number
  playing: boolean
  contextName: string
}

interface KuwoState {
  view: View
  /** The pages gone back from, the last one at the end. */
  back: View[]
  loading: boolean
  failed: string
  /** The home page's playlists. */
  picks: Playlist[]
  picksMore: boolean
  /** The page's own songs: a playlist's, the search's, or 最近播放's. */
  tracks: TrackList
  /** What played last (what 最近播放 lists). */
  recent: Song[]
  /** 我的歌单: the songs kept with the player's heart (this machine's own list, see `FAV_KEY`). */
  favs: Song[]
  /** 我的歌单页顶上那个「导入歌单」按钮，和它自己那个贴链接的窗口。 */
  importer: { open: boolean; link: string; busy: boolean; said: string }

  account: Account

  playback: Playback | null
  sound: SoundState
  /** What the song plays at (无损 / 320K / 128K / AAC), as the layer's answer said. */
  quality: string
  position: number
  duration: number
  volume: number
  fade: number
  /** A song the service wouldn't give (its words, said for a moment). */
  blocked: string
  blockedAll: boolean
  /** The full player, over the app. */
  nowOpen: boolean
  wordsOpen: boolean
  words: Words | null
  wordsFor: string
  wordsFailed: boolean

  open(view: View): void
  goBack(): void
  openHome(): Promise<void>
  openRecent(): void
  openFavs(): void
  /** Keeps the song being played in 我的歌单, or takes it out again. */
  toggleFav(): void
  setImport(fields: Partial<KuwoState['importer']>): void
  /** 按下「导入歌单」：起 Windows 自己那个贴链接的窗口，然后就等它把歌拿回来。 */
  openImportWindow(): Promise<void>
  /** Reads a shared playlist's link and puts all of its songs into 我的歌单 (the window's page in place). */
  importPlaylist(): Promise<void>
  openPlaylist(pick: { id: string; name: string; picture: string; creator: string }): Promise<void>
  search(words: string): Promise<void>
  nextPage(): Promise<void>
  reload(): Promise<void>

  loadAccount(): Promise<void>
  signOutAccount(): Promise<void>

  play(tracks: Song[], index: number, contextName: string): void
  toggle(): void
  nextSong(auto?: boolean): void
  previousSong(): void
  seek(seconds: number): void
  setNow(open: boolean): void
  setWords(open: boolean): void
  loadWords(song: Song): Promise<void>
  /** 封面图 404 时的回补（`<img onError>` 调它）。 */
  fixCover(song: Song): Promise<void>
}

const NO_TRACKS: TrackList = { songs: [], more: false, page: 1, loading: false, name: '', picture: '' }
const NO_ACCOUNT: Account = { signedIn: false, nickname: '', avatar: '', userId: 0 }
const RECENT_KEY = 'westplay-kuwo-recent'

function keptRecent(): Song[] {
  try {
    const kept = JSON.parse(window.localStorage.getItem(RECENT_KEY) || '[]')
    return Array.isArray(kept) ? (kept as Song[]).slice(0, 40) : []
  } catch {
    return []
  }
}

function noteRecent(song: Song): Song[] {
  const recent = [song, ...keptRecent().filter((each) => each.id !== song.id)].slice(0, 40)
  try {
    window.localStorage.setItem(RECENT_KEY, JSON.stringify(recent))
  } catch {
    // A full disk or a locked store: the list is a convenience, not the app.
  }
  return recent
}

/**
 * 我的歌单, kept on this machine.
 *
 * 2026-12-11 玩家要「我的歌单」入口。酷我不给第三方读账号里的歌单：它网页端的接口只有登录、搜索、
 * 歌单详情、取流这几条（`api/www` 下翻遍了，用户歌单一条都没有），社区里的音乐库也只把个人歌单
 * 支持到网易云/QQ/酷狗/汽水那几家。所以这个入口收的是这一层自己能拿到的：播放条上的心形，把歌
 * 存进这台机器的这张单子（和最近播放同一份存法）。
 */
const FAV_KEY = 'westplay-kuwo-favs'
/** 一张从 App 分享进来的歌单常常过百首，200 的旧上限会把它截掉：放到 400。 */
const FAV_CAP = 400

function keptFavs(): Song[] {
  try {
    const kept = JSON.parse(window.localStorage.getItem(FAV_KEY) || '[]')
    return Array.isArray(kept) ? (kept as Song[]).slice(0, FAV_CAP) : []
  } catch {
    return []
  }
}

function keepFavs(songs: Song[]): void {
  try {
    window.localStorage.setItem(FAV_KEY, JSON.stringify(songs.slice(0, FAV_CAP)))
  } catch {
    // Storage blocked: the list holds for this run only.
  }
}

/**
 * 分享链接里的东西：一张歌单，或者一首单曲 (2026-12-11 玩家选的那条轻量路).
 *
 * 酷我 App 分享出来的两种都是 H5 路径：歌单是 `newh5app/playlist_detail/<pid>`（也有带 `?pid=` 的），
 * 单曲是 `newh5app/play_detail/<rid>`——玩家第一次贴的就是后者（`play_detail/51574917`）。所以按路径
 * 先认，认不出再退一步认整条链接里最长的那串数字（纯数字贴进来也收）。
 */
export interface ShareTarget {
  kind: 'playlist' | 'song'
  id: string
}

export function shareTarget(link: string): ShareTarget | null {
  const trimmed = link.trim()
  if (!trimmed) return null
  const list = trimmed.match(/playlist(?:_detail)?\/(\d{5,})/i) || trimmed.match(/[?&](?:pid|playlistId)=(\d{5,})/i)
  if (list) return { kind: 'playlist', id: list[1] }
  const song = trimmed.match(/play_detail\/(\d{5,})/i) || trimmed.match(/[?&](?:mid|musicId|rid)=(\d{5,})/i)
  if (song) return { kind: 'song', id: song[1] }
  if (/^\d{5,}$/.test(trimmed)) return { kind: 'playlist', id: trimmed }
  const longest = trimmed.match(/\d{7,}/g)
  if (!longest) return null
  return { kind: 'playlist', id: longest.sort((a, b) => b.length - a.length)[0] }
}

// --- the sound -----------------------------------------------------------------------------------

/** The one element the app plays through. */
const audio = new Audio()
audio.preload = 'auto'
// The graph that gives it space has to read the element's output, which CORS allows: the layer's stream
// route answers every byte with `Access-Control-Allow-Origin: *`.
audio.crossOrigin = 'anonymous'

/** The room-and-width effect over that element (see `spatial.ts`): built once, switched by its own state. */
const spatial = attachSpatial(audio)

const VOLUME_KEY = 'westplay-kuwo-volume'
const DEFAULT_VOLUME = 0.8

function keptVolume(): number {
  try {
    const stored = window.localStorage.getItem(VOLUME_KEY)
    if (stored === null || stored.trim() === '') return DEFAULT_VOLUME
    const level = Number(stored)
    return Number.isFinite(level) ? Math.min(1, Math.max(0, level)) : DEFAULT_VOLUME
  } catch {
    return DEFAULT_VOLUME
  }
}

function soundLevel(): void {
  const { volume, fade } = useKuwo.getState()
  audio.volume = Math.min(1, Math.max(0, volume * fade))
}

/** The player's volume, as its slider is dragged: shown at once, kept for the next run, the sound set to it. */
export function setVolume(share: number): void {
  const volume = Math.min(1, Math.max(0, Number.isFinite(share) ? share : 0))
  useKuwo.setState({ volume })
  try {
    window.localStorage.setItem(VOLUME_KEY, String(volume))
  } catch {
    // Storage blocked: the volume holds for this run only.
  }
  soundLevel()
}

export function volumeNow(): number {
  return useKuwo.getState().volume
}

/** Puts the song through the truck's speakers (the cab's own graph, `apps/cabSound.ts`). */
function holdSpatial(): void {
  spatial.set(true)
}

export function setFade(share: number): void {
  useKuwo.setState({ fade: Math.min(1, Math.max(0, Number.isFinite(share) ? share : 1)) })
  soundLevel()
}

const PAUSE_FADE_MS = 360
const PLAY_FADE_MS = 320

let rampTimer: number | undefined

function stopRamp(): void {
  if (rampTimer === undefined) return
  window.clearInterval(rampTimer)
  rampTimer = undefined
}

function rampTo(to: number, ms: number, done?: () => void): void {
  stopRamp()
  const from = useKuwo.getState().fade
  const started = performance.now()
  rampTimer = window.setInterval(() => {
    const t = Math.min(1, (performance.now() - started) / ms)
    setFade(from + (to - from) * t)
    if (t >= 1) {
      stopRamp()
      done?.()
    }
  }, 30)
}

export function pauseWithFade(): void {
  const playback = useKuwo.getState().playback
  if (!playback || !playback.playing) return
  useKuwo.setState({ playback: { ...playback, playing: false } })
  rampTo(0, PAUSE_FADE_MS, () => {
    audio.pause()
    setFade(1)
  })
}

export function playWithFade(): void {
  const playback = useKuwo.getState().playback
  if (!playback) return
  useKuwo.setState({ playback: { ...playback, playing: true } })
  setFade(0)
  spatial.wake()
  void audio.play().catch(() => {
    // The stream didn't start: the page still says it plays, as the player asked.
  })
  rampTo(1, PLAY_FADE_MS)
}

let token = 0
let streak = 0

audio.addEventListener('timeupdate', () => {
  useKuwo.setState({ position: audio.currentTime })
})
audio.addEventListener('loadedmetadata', () => {
  if (Number.isFinite(audio.duration)) useKuwo.setState({ duration: audio.duration })
})
audio.addEventListener('ended', () => useKuwo.getState().nextSong(true))
audio.addEventListener('error', () => {
  const state = useKuwo.getState()
  if (state.sound === 'loading') useKuwo.setState({ sound: 'failed' })
})

/** Plays the song at `index`, asking the layer where its audio is. */
async function start(index: number): Promise<void> {
  const state = useKuwo.getState()
  const playback = state.playback
  if (!playback) return
  const song = playback.tracks[index]
  if (!song) return
  const mine = ++token
  useKuwo.setState({ position: 0, duration: song.duration, sound: 'loading', quality: '' })
  try {
    const found = await songUrl(song)
    if (mine !== token) return
    if (!found.url || found.code < 0) {
      // The service keeps this one for its paid listeners: said, and the next one goes on (three refused in
      // a row means the list really is all paid, and the skipping stops).
      streak += 1
      useKuwo.setState({ sound: 'blocked', blocked: song.name, blockedAll: streak >= 3 })
      if (streak < 3) {
        window.setTimeout(() => {
          if (token === mine) useKuwo.getState().nextSong(true)
        }, 2600)
      }
      return
    }
    audio.src = found.url
    audio.currentTime = 0
    soundLevel()
    spatial.wake()
    holdSpatial()
    setFade(0)
    await audio.play()
    if (mine !== token) return
    streak = 0
    useKuwo.setState({ sound: 'playing', blocked: '', blockedAll: false, quality: found.quality || '' })
    rampTo(1, PLAY_FADE_MS)
    if (!song.picture) void fillCover(song, mine)
  } catch {
    if (mine !== token) return
    useKuwo.setState({ sound: 'failed' })
  }
}

/**
 * A song answered without a cover (the search list's usual): the record is asked once and the cover put on the
 * song being played, so the player and the full page show the album rather than the placeholder (owner 2026-12-11).
 */
async function fillCover(song: Song, mine: number): Promise<void> {
  try {
    const record = await songRecord(song.id)
    if (mine !== token || !record.picture) return
    useKuwo.setState((state) => {
      const playback = state.playback
      if (!playback) return state
      const tracks = playback.tracks.map((each) =>
        each.id === song.id ? { ...each, picture: record.picture, album: each.album || record.album } : each,
      )
      const favs = state.favs.map((each) => (each.id === song.id ? { ...each, picture: record.picture } : each))
      const recent = state.recent.map((each) => (each.id === song.id ? { ...each, picture: record.picture } : each))
      return { playback: { ...playback, tracks }, favs, recent }
    })
  } catch {
    // The record didn't answer: the placeholder stays, the song plays either way.
  }
}

/** 已经试过补图的歌（键是 rid + 那条坏地址），免得同一张坏图反复回源。 */
const coverTried = new Set<string>()

/**
 * 封面地址有、图却是 404 的那类（2026-12-11 玩家：蜗牛/周杰伦 左边空框）。
 *
 * 列表（`r.s`）给的 `web_albumpic_short` 对没有专辑的上传是拿歌手图拼出来的假路径，`albumcover/…` 直接
 * 404——但 `musicInfo` 的 `pic/albumpic` 指向同一张图的 `starheads/…`，那条是 200 的。所以图一报错，
 * 就拿单曲记录里那张换上去；换上去还报错，就把地址清空、让占位符号露出来，盒子不再空着。
 */
async function fixCover(song: Song): Promise<void> {
  const key = `${song.id}|${song.picture}`
  if (coverTried.has(key)) return
  coverTried.add(key)
  let next = ''
  try {
    const record = await songRecord(song.id)
    next = record.picture && record.picture !== song.picture ? record.picture : ''
  } catch {
    next = ''
  }
  const patch = (each: Song): Song => (each.id === song.id ? { ...each, picture: next } : each)
  useKuwo.setState((state) => {
    const playback = state.playback
    return {
      playback: playback ? { ...playback, tracks: playback.tracks.map(patch) } : playback,
      favs: state.favs.map(patch),
      recent: state.recent.map(patch),
      tracks: { ...state.tracks, songs: state.tracks.songs.map(patch) },
    }
  })
}

export const useKuwo = create<KuwoState>((set, get) => ({  view: { kind: 'home' },
  back: [],
  loading: false,
  failed: '',
  picks: [],
  picksMore: false,
  tracks: NO_TRACKS,
  recent: keptRecent(),
  favs: keptFavs(),
  importer: { open: false, link: '', busy: false, said: '' },

  account: NO_ACCOUNT,

  playback: null,
  sound: 'idle',
  quality: '',
  position: 0,
  duration: 0,
  volume: keptVolume(),
  fade: 1,
  blocked: '',
  blockedAll: false,
  nowOpen: false,
  wordsOpen: false,
  words: null,
  wordsFor: '',
  wordsFailed: false,

  open(view) {
    set((state) => {
      const same = state.view.kind === view.kind && ('id' in state.view ? state.view.id : '') === ('id' in view ? view.id : '')
      return {
        view,
        back: same ? state.back : [...state.back, state.view],
        failed: '',
        tracks: same ? state.tracks : NO_TRACKS,
      }
    })
  },
  goBack() {
    set((state) => {
      const back = state.back.slice(0, -1)
      const view = state.back[state.back.length - 1] ?? { kind: 'home' as const }
      return { back, view, tracks: NO_TRACKS, failed: '' }
    })
  },

  async openHome() {
    set({ view: { kind: 'home' }, back: [], tracks: NO_TRACKS, failed: '', loading: get().picks.length === 0 })
    try {
      const answer = await playlists(1)
      set({ picks: answer.playlists, picksMore: answer.more, loading: false, failed: '' })
    } catch {
      set({ loading: false, failed: 'layer' })
    }
  },

  openRecent() {
    get().open({ kind: 'recent' })
    const recent = get().recent
    set({ tracks: { ...NO_TRACKS, songs: recent, name: '最近播放', picture: recent[0]?.picture ?? '' } })
  },

  openFavs() {
    get().open({ kind: 'favs' })
    const favs = get().favs
    set({ tracks: { ...NO_TRACKS, songs: favs, name: '我的歌单', picture: favs[0]?.picture ?? '' } })
  },

  toggleFav() {
    const playback = get().playback
    const song = playback?.tracks[playback.index]
    if (!song) return
    const kept = get().favs.some((each) => each.id === song.id)
    const favs = kept ? get().favs.filter((each) => each.id !== song.id) : [song, ...get().favs]
    keepFavs(favs)
    set({ favs })
    const state = get()
    if (state.view.kind === 'favs') set({ tracks: { ...state.tracks, songs: favs, name: '我的歌单' } })
  },

  setImport(fields) {
    set({ importer: { ...get().importer, ...fields } })
  },
  /**
   * 按下「导入歌单」：不在车机里开输入框，让这一层在 Windows 上弹自己那个对话框 (`/kuwo/import/window`)，
   * 玩家在桌面上 Ctrl+V 贴链接（2026-12-11 玩家的原话）。开不起来才退回页面上这个输入框。
   */
  async openImportWindow() {
    if (get().importer.busy) return
    set({ importer: { ...get().importer, open: false, busy: true, said: IMPORT_WAITING } })
    try {
      const answer = await importWindowOpen()
      if (!answer.ok) {
        set({ importer: { ...get().importer, open: true, busy: false, said: '' } })
        return
      }
      watchImport()
    } catch {
      // 这一层不认这条路由（旧版）：还是页面上的输入框。
      set({ importer: { ...get().importer, open: true, busy: false, said: '' } })
    }
  },

  /**
   * 贴一条分享链接，把它的歌收进 我的歌单 (2026-12-11 玩家选的那条轻量路).
   *
   * 账号里的歌单读不到（酷我网页端没有这条路，勘察见 `FAV_KEY` 上面的注释），但**歌单本身的详情**是
   * 公开的：玩家在酷我 App 里分享出来，链接里带 id，这一页拿着 id 去问已有的 `/kuwo/playlist`，一页
   * 一页把歌取全，再并进本机这张单子（同一首不重复，新取来的排前面）。
   *
   * 分享出来的也可能是一首单曲（`play_detail/<rid>`，玩家第一次贴的就是这种）：那就只收这一首。
   * （这个是��面上那个输入框用的，系统窗口那条路走 `openImportWindow` + `watchImport`。）
   */
  async importPlaylist() {
    const link = get().importer.link.trim()
    if (!link || get().importer.busy) return
    const target = shareTarget(link)
    if (!target) {
      set({ importer: { ...get().importer, said: '没认出链接里的 id：贴酷我 App 里「分享」出来的那条' } })
      return
    }
    set({ importer: { ...get().importer, busy: true, said: '正在读取…' } })
    try {
      if (target.kind === 'song') {
        const record = await songRecord(target.id)
        added(record.id ? [record] : [], record.name, 'song', '')
        return
      }
      const got: Song[] = []
      let name = ''
      for (let page = 1; page <= 30; page += 1) {
        const answer = await playlistSongs(target.id, page)
        if (!name) name = answer.name
        if (answer.songs.length === 0) break
        const fresh = answer.songs.filter((each) => !got.some((seen) => seen.id === each.id))
        got.push(...fresh)
        if (!answer.more) break
      }
      added(got, name, 'playlist', '')
    } catch {
      // 猜错了路子（一串数字其实是单曲 id）：再按单曲问一次。
      if (target.kind === 'playlist') {
        try {
          const record = await songRecord(target.id)
          if (record.id) {
            added([record], record.name, 'song', '')
            return
          }
        } catch {
          // 两样都不是：下面统一说没取到。
        }
      }
      set({ importer: { ...get().importer, busy: false, said: '音乐数据层没有响应，稍后再试' } })
    }
  },

  async openPlaylist(pick) {
    get().open({ kind: 'playlist', ...pick })
    set({ loading: true, tracks: { ...NO_TRACKS, name: pick.name, picture: pick.picture } })
    try {
      const answer = await playlistSongs(pick.id, 1)
      set({
        loading: false,
        tracks: {
          songs: answer.songs,
          more: Boolean(answer.more),
          page: 1,
          loading: false,
          name: answer.name || pick.name,
          picture: pick.picture,
        },
      })
    } catch {
      set({ loading: false, failed: 'layer' })
    }
  },

  async search(words) {
    const trimmed = words.trim()
    if (!trimmed) return
    get().open({ kind: 'results', query: trimmed })
    set({ loading: true, tracks: { ...NO_TRACKS, name: trimmed } })
    try {
      const answer = await searchSongs(trimmed, 1)
      set({
        loading: false,
        tracks: { songs: answer.songs, more: answer.songs.length >= 20, page: 1, loading: false, name: trimmed, picture: '' },
      })
    } catch {
      set({ loading: false, failed: 'layer' })
    }
  },

  async nextPage() {
    const state = get()
    const view = state.view
    const tracks = state.tracks
    if (tracks.loading || !tracks.more) return
    const page = tracks.page + 1
    set({ tracks: { ...tracks, loading: true } })
    try {
      let answer: SongsAnswer
      if (view.kind === 'playlist') answer = await playlistSongs(view.id, page)
      else if (view.kind === 'results') answer = await searchSongs(view.query, page)
      else return
      const added = answer.songs
      set((now) => ({
        tracks: {
          ...now.tracks,
          songs: [...now.tracks.songs, ...added],
          page,
          loading: false,
          more: added.length > 0 && (now.view.kind === 'results' ? added.length >= 20 : added.length >= 30),
        },
      }))
    } catch {
      set((now) => ({ tracks: { ...now.tracks, loading: false } }))
    }
  },

  async reload() {
    const state = get()
    const view = state.view
    set({ failed: '' })
    switch (view.kind) {
      case 'home':
        await state.openHome()
        break
      case 'playlist':
        await state.openPlaylist({ id: view.id, name: view.name, picture: view.picture, creator: view.creator })
        break
      case 'results':
        await state.search(view.query)
        break
      case 'recent':
        state.openRecent()
        break
      case 'favs':
        state.openFavs()
        break
    }
  },

  async loadAccount() {
    try {
      const answer = await accountInfo()
      set({ account: answer.account })
    } catch {
      // No layer, no account card: the app still plays as a guest.
    }
  },
  async signOutAccount() {
    try {
      await signOut()
    } catch {
      // The layer may already have forgotten it; the page forgets it either way.
    }
    set({ account: NO_ACCOUNT })
  },

  play(tracks, index, contextName) {
    streak = 0
    set({ playback: { tracks, index, playing: true, contextName } })
    const song = tracks[index]
    if (song) set({ recent: noteRecent(song) })
    void start(index)
    if (song && get().nowOpen) void get().loadWords(song)
  },
  toggle() {
    const playback = get().playback
    if (!playback) return
    if (get().sound === 'blocked' || get().sound === 'failed') {
      void start(playback.index)
      return
    }
    if (audio.paused) playWithFade()
    else pauseWithFade()
  },
  nextSong(auto = false) {
    const state = get()
    const playback = state.playback
    if (!playback) return
    const next = playback.index + 1
    if (next >= playback.tracks.length) {
      audio.pause()
      set({ playback: { ...playback, playing: false }, sound: auto ? 'idle' : state.sound })
      return
    }
    const song = playback.tracks[next]
    set({ playback: { ...playback, index: next, playing: true } })
    if (song) set({ recent: noteRecent(song) })
    void start(next)
    if (song && get().nowOpen) void get().loadWords(song)
  },
  previousSong() {
    const playback = get().playback
    if (!playback) return
    if (audio.currentTime > 4) {
      audio.currentTime = 0
      return
    }
    const before = Math.max(0, playback.index - 1)
    set({ playback: { ...playback, index: before, playing: true } })
    void start(before)
    const song = playback.tracks[before]
    if (song && get().nowOpen) void get().loadWords(song)
  },
  seek(seconds) {
    if (!Number.isFinite(audio.duration)) return
    audio.currentTime = Math.min(Math.max(0, seconds), audio.duration)
    set({ position: audio.currentTime })
  },
  setNow(open) {
    set({ nowOpen: open, wordsOpen: open ? get().wordsOpen : false })
    if (open) {
      const playback = get().playback
      const song = playback?.tracks[playback.index]
      if (song) void get().loadWords(song)
    }
  },
  setWords(open) {
    set({ wordsOpen: open })
    if (open) {
      const playback = get().playback
      const song = playback?.tracks[playback.index]
      if (song) void get().loadWords(song)
    }
  },
  async loadWords(song) {
    if (get().wordsFor === song.id && get().words !== null) return
    set({ wordsFor: song.id, words: null, wordsFailed: false })
    try {
      const answer = await songLyric(song)
      if (get().wordsFor !== song.id) return
      const words = parseLrc(answer.lrc || '', answer.translation || '')
      set({ words: words.lines.length > 0 ? words : null, wordsFailed: false })
    } catch {
      set({ words: null, wordsFailed: true })
    }
  },
  async fixCover(song) {
    await fixCover(song)
  },
}))

/** 系统窗口开着的时候，页面上这一行说的是这句（窗口关掉而链接没进来时，也靠它认出来）。 */
const IMPORT_WAITING = '在 Windows 窗口里贴链接…'

let watchTimer: number | undefined

/** 把取回来的歌并进 我的歌单（同一首不重复，新来的排前面），结果写在导入状态里。 */
function added(got: Song[], name: string, kind: 'playlist' | 'song', error: string): void {
  const state = useKuwo.getState()
  if (got.length === 0) {
    useKuwo.setState({
      importer: { ...state.importer, busy: false, said: error || '没有取到歌：链接是不是过期了' },
    })
    return
  }
  const kept = state.favs.filter((each) => !got.some((fresh) => fresh.id === each.id))
  const favs = [...got, ...kept].slice(0, FAV_CAP)
  keepFavs(favs)
  const what = kind === 'song' ? `已加入这首 · ${name}` : `已加入 ${got.length} 首 · ${name || '歌单'}`
  useKuwo.setState({ favs, importer: { ...useKuwo.getState().importer, busy: false, link: '', said: what } })
  if (state.view.kind === 'favs') {
    useKuwo.setState({
      tracks: { ...useKuwo.getState().tracks, songs: favs, name: '我的歌单', picture: favs[0]?.picture ?? '' },
    })
  }
}

/**
 * 那个窗口开着的时候，每 1.5 秒问一次这一层：贴了没有、取完没有。取完了就把歌收进 我的歌单，
 * 窗口是取消掉的（还是等着）就收手。
 */
function watchImport(): void {
  if (watchTimer !== undefined) window.clearTimeout(watchTimer)
  const tick = async () => {
    watchTimer = undefined
    let answer: Awaited<ReturnType<typeof importPendingNow>>
    try {
      answer = await importPendingNow()
    } catch {
      watchTimer = window.setTimeout(tick, 1800)
      return
    }
    if (answer.state === 'done') {
      added(answer.songs, answer.name, answer.songs.length > 1 ? 'playlist' : 'song', answer.error)
      return
    }
    if (answer.state === 'idle') {
      const importer = useKuwo.getState().importer
      useKuwo.setState({
        importer: {
          ...importer,
          busy: false,
          said: importer.said === IMPORT_WAITING ? '窗口关掉了：链接没贴进来' : importer.said,
        },
      })
      return
    }
    watchTimer = window.setTimeout(tick, 1500)
  }
  watchTimer = window.setTimeout(tick, 900)
}

/** Asks the host where the shared layer is, once, as the app opens (its port is NetEase's too). */
export function followLayer(): () => void {
  return followLayerPort()
}

// --- as one of the cab's players (musicWithGame.ts, keybinds, the Dashboard's Now Playing) ----------

export function playingHere(): boolean {
  const playback = useKuwo.getState().playback
  return playback !== null && playback.playing && useKuwo.getState().sound === 'playing'
}

export function pendingHere(): boolean {
  return useKuwo.getState().sound === 'loading'
}

export function pauseHere(): void {
  const playback = useKuwo.getState().playback
  if (!playback) return
  stopRamp()
  audio.pause()
  setFade(1)
  useKuwo.setState({ playback: { ...playback, playing: false } })
}

export function resumeHere(): void {
  const playback = useKuwo.getState().playback
  if (!playback) return
  stopRamp()
  soundLevel()
  void audio.play().catch(() => {
    // The sound didn't start (the stream gone): the page still says it plays, as the player asked.
  })
  useKuwo.setState({ playback: { ...playback, playing: true } })
}

export function skipTrack(direction: 1 | -1): void {
  if (direction === 1) useKuwo.getState().nextSong()
  else useKuwo.getState().previousSong()
}

export function subscribePlaying(changed: (started: boolean) => void): () => void {
  return useKuwo.subscribe((now, before) => {
    const plays = now.playback?.playing === true
    const played = before.playback?.playing === true
    if (plays && !played) changed(true)
    else if (!plays && played) changed(false)
  })
}

/**
 * What Kuwo plays, as the Dashboard's Now Playing takes music, and its cover; `null` while nothing does.
 */
export function useKuwoSource(): { source: MediaSource; artwork: string | null } | null {
  const playback = useKuwo((state) => state.playback)
  const sound = useKuwo((state) => state.sound)
  const position = useKuwo((state) => state.position)
  const duration = useKuwo((state) => state.duration)
  const track = playback ? playback.tracks[playback.index] : undefined
  if (!playback || !track) return null
  const playing = playback.playing && sound === 'playing'
  return {
    source: {
      id: 'westplay-kuwo',
      service: 'kuwo',
      title: track.name,
      artist: track.artists.join(' / '),
      album: track.album,
      artwork: track.picture || null,
      status: playing ? 'playing' : 'paused',
      positionMs: Math.round(position * 1000),
      positionAt: Date.now(),
      durationMs: Math.round(duration * 1000),
      controls: { playPause: true, next: true, previous: true, shuffle: false, repeat: false },
      shuffle: null,
      repeat: null,
    },
    artwork: track.picture || null,
  }
}
