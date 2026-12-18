import { create, useStore } from 'zustand'
import { createJSONStorage, persist } from 'zustand/middleware'
import {
  isInHost,
  postToHost,
  type YouTubeAnswer,
  type YouTubeChannel,
  type YouTubeCommand,
  type YouTubePlaylist,
  type YouTubeState,
  type YouTubeVideo,
} from '../../../shared/host'
import { whenTransitionEnds } from '../../state/launch'
import { type Account, keptAccount } from './account'
import { follow, isSeason, type Loading, sameVideo } from './follow'
import { previewAnswer } from './preview'

/**
 * The YouTube app's state: the video playing (YouTube's own player plays it, hidden under the page, in the
 * host: westplay_host::youtube), whether its player is open full screen, its Up next, and what's kept on
 * this PC (the searches made and the videos watched, for Home: YouTube has no Home for a player not signed
 * in).
 */
interface YouTubeStore {
  /** This player's latest report and the time it arrived (performance.now()). */
  state: YouTubeState | null
  stateAt: number
  /** The video opened last (shown before YouTube's player has it, and after). */
  current: YouTubeVideo | null
  /**
   * The ids the page itself reports for the video open: Bilibili's season pages play one of their episodes
   * (`ss47836` opens `ep830494`), and the page reports the node it plays. Kept so what plays can be told
   * from what was asked for (owner 2026-11-26: "番剧的视频无法加载" — the app asked for `ss47836`, was told
   * about `ep830494`, took them for different videos and left the screen black).
   */
  playingAs: string | null
  /** The player is open, full screen. */
  open: boolean
  /** The player was left open (the player went elsewhere, it didn't close it): YouTube opens on it again. */
  returnToPlayer: boolean
  /** Opened that way (onto a video already playing): the sidebar stays a moment before stepping aside. */
  holdSidebar: boolean
  /** The pages open over Home, the one showing last. */
  views: View[]
  /** Bilibili's own section showing (its rail's): its front page, its ranking, its series. YouTube has none
   * (`home` kept for it). */
  section: 'home' | 'selected' | 'ranking' | 'bangumi' | 'film'
  /** Bilibili's own dark page (its rail's moon): the app's surface only, the truck's appearance untouched. */
  dark: boolean
  /** Which of Bilibili's own pages beside its rail shows: the player's own (their avatar), their messages, or
   * their 动态. `null`: the section's list (`section`). YouTube has none. */
  page: 'profile' | 'messages' | 'dynamics' | null
  /** Which part of a series is playing (its 选集's own number), 1 for a video with none. */
  part: number
  /** The current video's Up next (`null` until YouTube has answered). */
  upNext: YouTubeVideo[] | null
  /** The playlist playing, in its order (Next and autoplay go through it, in place of Up next). */
  queue: Queue | null
  /** The captions for every video: the track last picked (its language on the videos after), or none. */
  captions: string | null
  /** The picture's quality for every video: `auto` (YouTube's own choice), or the most it's to be. */
  quality: string
  /** The playback speed, on every video until changed (not kept past WestPlay: YouTube's app's way). */
  rate: number
  /** The newest first. */
  searches: string[]
  /** The videos watched, newest first, and how far: for Continue watching. */
  watched: Watched[]
  /** The player's volume, 0-100, for every video, and whether it's muted (the volume kept for after). */
  volume: number
  muted: boolean
  /** Whether YouTube is signed in, and the picture for the player (the host says; `null`: not known yet).
   * Only shown, never kept. */
  account: Account | null
  /** Google's sign-in window is open on the PC's desktop. */
  signingIn: boolean
  /** Where the video shows through the page outside the full-screen player (Now playing's picture): the
   * CarPlay area is cut open there (Shell.tsx), in its own pixels. */
  hole: Hole | null
}

/** A rounded rectangle of the CarPlay area, in its CSS pixels. */
export interface Hole {
  x: number
  y: number
  width: number
  height: number
  radius: number
  /** The top corners' rounding, where it isn't `radius` (Safari's page, square under its bars). */
  top?: number
}

/** A playlist being played: its videos so far, and YouTube's token for more of them. */
export interface Queue {
  playlist: string
  title: string
  videos: YouTubeVideo[]
  more: string | null
}

export interface Watched {
  video: YouTubeVideo
  /** Seconds watched, of `duration`. */
  time: number
  duration: number
}

/** YouTube's qualities, from the least (`highres`: above 4K). */
export const QUALITIES = [
  'tiny',
  'small',
  'medium',
  'large',
  'hd720',
  'hd1080',
  'hd1440',
  'hd2160',
  'hd2880',
  'highres',
]

/** How many searches and videos are kept. */
const SEARCHES_KEPT = 8
const WATCHED_KEPT = 24

const createVideoStore = (name: string) => create<YouTubeStore>()(
  persist(
    (): YouTubeStore => ({
      state: null,
      stateAt: 0,
      current: null,
      playingAs: null,
      open: false,
      returnToPlayer: false,
      holdSidebar: false,
      views: [],
      section: 'home',
      // Its own page starts dark (its client's night), the owner's ask (2026-11-22).
      dark: true,
      page: null,
      part: 1,
      upNext: null,
      queue: null,
      captions: null,
      quality: 'auto',
      rate: 1,
      searches: [],
      watched: [],
      volume: 100,
      muted: false,
      // Outside WestPlay (a plain browser) there's no host to say: the preview starts signed out.
      account: isInHost() ? null : { signedIn: false, avatar: null },
      signingIn: false,
      hole: null,
    }),
    {
      name,
      version: 1,
      storage: createJSONStorage(() => localStorage),
      partialize: (store) => ({
        searches: store.searches,
        watched: store.watched,
        volume: store.volume,
        muted: store.muted,
        captions: store.captions,
        quality: store.quality,
        // Signed in or not, and the picture's address (shown at once as WestPlay starts,
        // not 5 to 7 seconds on as YouTube's page says it; replaced as it does, signed out on signing out).
        account: store.account,
      }),
      // Kept by an earlier WestPlay (or edited): only what's sound.
      merge: (stored, current) => {
        const { searches, watched, volume, muted, captions, quality, account } = (stored ?? {}) as Partial<YouTubeStore>
        return {
          ...current,
          account: keptAccount(account) ?? current.account,
          captions: typeof captions === 'string' && /^[\w.-]{1,64}$/.test(captions) ? captions : null,
          quality:
            typeof quality === 'string' && (quality === 'auto' || QUALITIES.includes(quality)) ? quality : 'auto',
          volume: typeof volume === 'number' && volume >= 0 && volume <= 100 ? Math.round(volume) : 100,
          muted: muted === true,
          searches: Array.isArray(searches)
            ? searches.filter((s) => typeof s === 'string').slice(0, SEARCHES_KEPT)
            : [],
          watched: Array.isArray(watched)
            ? watched.filter((w) => typeof w?.video?.video === 'string').slice(0, WATCHED_KEPT)
            : [],
        }
      },
    },
  ),
)

export type VideoSite = 'youtube' | 'bilibili'

// The CN release saved Bilibili's history and account under the old YouTube key.
export const useBilibili = createVideoStore('westplay.youtube')
export const useYouTube = createVideoStore('westplay.youtube.web')
export const useVideoSite = create<VideoSite>(() => 'youtube')
export const currentSite = useVideoSite.getState

export function videoStore(site = currentSite()) {
  return site === 'bilibili' ? useBilibili : useYouTube
}

export function useActiveVideo<T>(select: (store: YouTubeStore) => T): T {
  return useStore(videoStore(useVideoSite()), select)
}

export function setSite(which: VideoSite): void {
  if (which === currentSite()) return
  if (videoStore().getState().open) leavePlayer()
  useVideoSite.setState(which, true)
  lastSeek.at = -Infinity
}

/** Tells YouTube's player, or YouTube, what to do (or Bilibili's, when that's the site it shows). */
export function command(command: YouTubeCommand, to = currentSite()): void {
  if (command.action === 'show') shows[to]++
  postToHost({ type: to, command })
}

/** How many times the picture has been placed (`show`), to tell whether it was placed again since. */
const shows = { youtube: 0, bilibili: 0 }

// Questions for YouTube, by id, waiting for their answers.
let questions = 0
const waiting = new Map<number, (answer: YouTubeAnswer) => void>()
/** How long YouTube has to answer, ms. */
const ANSWER_MS = 20_000

export type Question =
  | { action: 'search'; query: string; more?: string; filter?: 'channels' | 'playlists' | 'bangumi' | 'film' }
  | { action: 'suggest'; query: string }
  | { action: 'related'; video: string }
  | { action: 'feed'; which: 'home' | 'selected' | 'ranking' | 'bangumi' | 'film' | 'subscriptions'; more?: string }
  | { action: 'sections'; which: 'bangumi' | 'film' }
  | { action: 'shelf'; row: string; film?: boolean; more?: string }
  | { action: 'channel'; channel: string; more?: string }
  | { action: 'subscribe'; channel: string; on: boolean }
  | { action: 'playlist'; playlist: string; more?: string }
  | { action: 'detail'; video: string }
  | { action: 'profile' }
  | { action: 'dynamics'; video?: boolean; more?: string }
  | { action: 'messages'; kind: 'chat' | 'reply' | 'at' | 'like' }
  | { action: 'library'; kind: 'history' | 'later' | 'favorites'; more?: string }
  | { action: 'comments'; video: string; sort?: 'hot' | 'new'; more?: string }
  | { action: 'danmaku'; video: string; part?: number }
  | { action: 'sendDanmaku'; video: string; text: string; at: number; part?: number }

/** What a search shows: everything, channels or playlists only, or (Bilibili's own tabs) series or films only. */
export type SearchFilter = 'all' | 'channels' | 'playlists' | 'bangumi' | 'film'

/** A page the app has open over Home: a search's results, a channel's or a playlist's (what's known of it so
 * far: at least its id and name), or one row of a series page, all of it. `id`: a new page each time. */
export type View =
  | { kind: 'results'; query: string; filter: SearchFilter; id: number }
  | { kind: 'channel'; channel: Pick<YouTubeChannel, 'channel' | 'name'> & Partial<YouTubeChannel>; id: number }
  | { kind: 'playlist'; playlist: KnownPlaylist; id: number }
  | { kind: 'shelf'; title: string; row: string; film: boolean; id: number }

/** What's known of a playlist before its page answers. */
export type KnownPlaylist = Pick<YouTubePlaylist, 'playlist' | 'title'> & Partial<YouTubePlaylist>

let views = 0

/** A search's results, over Home (over the results it replaces, if they're what's showing). */
export function openResults(query: string, filter: SearchFilter = 'all'): void {
  videoStore().setState((store) => {
    const top = store.views.at(-1)
    const kept = top?.kind === 'results' ? store.views.slice(0, -1) : store.views
    return { views: [...kept, { kind: 'results', query, filter, id: ++views }] }
  })
}

/** A playlist's page, over what's open. */
export function openPlaylist(playlist: KnownPlaylist): void {
  videoStore().setState((store) => ({ views: [...store.views, { kind: 'playlist', playlist, id: ++views }] }))
}

/** A channel's page, over what's open. */
export function openChannel(channel: View & { kind: 'channel' } extends { channel: infer C } ? C : never): void {
  videoStore().setState((store) => ({ views: [...store.views, { kind: 'channel', channel, id: ++views }] }))
}

/** One row of a series page, all of it (its 查看更多), over what's open. */
export function openShelf(title: string, row: string, film: boolean): void {
  videoStore().setState((store) => ({ views: [...store.views, { kind: 'shelf', title, row, film, id: ++views }] }))
}

/** Bilibili's rail: which of its sections shows (its pages closed, so the section's own list is it). */
export function setSection(section: 'home' | 'selected' | 'ranking' | 'bangumi' | 'film'): void {
  videoStore().setState({ section, views: [], page: null })
}

/** Bilibili's own dark page, or the light one (`dark`), for this app alone. */
export function setDark(dark: boolean): void {
  videoStore().setState({ dark })
}

/** Bilibili's own page beside its rail: the player's own (their videos), their messages, their 动态, or
 * (`null`) the section's list again. */
export function setPage(page: 'profile' | 'messages' | 'dynamics' | null): void {
  videoStore().setState({ page, views: [] })
}

/** Back from the page on top. */
export function goBack(): void {
  videoStore().setState((store) => ({ views: store.views.slice(0, -1) }))
}

/** Back to Home. */
export function goHome(): void {
  videoStore().setState({ views: [] })
}

/** Asks YouTube (through its page in the host); `failed` when it doesn't answer in time. Outside the host
 * (a plain browser), invented videos answer. */
export function ask(question: Question, to = currentSite()): Promise<YouTubeAnswer> {
  if (!isInHost()) return previewAnswer(question)
  const id = ++questions
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      waiting.delete(id)
      resolve({ failed: true })
    }, ANSWER_MS)
    waiting.set(id, (answer) => {
      clearTimeout(timer)
      resolve(answer)
    })
    command({ ...question, id }, to)
  })
}

export function receiveAnswer(id: number, answer: YouTubeAnswer): void {
  const answered = waiting.get(id)
  waiting.delete(id)
  answered?.(answer)
}

// The video asked for and not yet reported by YouTube's player (follow.ts).
const loading: Record<VideoSite, Loading | null> = { youtube: null, bilibili: null }
// Whether a report has come since the page loaded (the first one puts YouTube's picture where it belongs).
const reported = { youtube: false, bilibili: false }

/** Update the reporting player even if its sibling is the one on screen. */
export function receiveState(state: YouTubeState | null, from = currentSite()): void {
  const now = performance.now()
  const store = videoStore(from)
  store.setState({ state, stateAt: now })

  const { current: shown, open } = store.getState()
  // What the page calls the video it plays (`ss…` asked for, `ep…` reported): kept before the follow
  // replaces the ask, so the player's own test of what it shows tells them from another video.
  const asked = loading[from]
  const followed = follow(shown?.video ?? null, state?.video ?? null, asked, now)
  loading[from] = followed.loading
  if (state?.video && shown && sameVideo({ video: shown.video, at: 0, also: asked?.also }, state.video)) {
    store.setState({ playingAs: state.video })
  }
  if (followed.shown === 'clear') {
    store.setState({ current: null, open: false, upNext: null, queue: null, playingAs: null })
  }
  if (followed.shown === 'restore' && state?.video) restore(state, from)
  // The page (re)loaded with YouTube running: its picture is under the page until something shows it.
  if (state && !reported[from] && !open) command({ action: 'hide' }, from)
  reported[from] = state !== null
  const { current } = store.getState()
  // How far the video playing is, for Continue watching (a live stream has no "how far").
  if (state && current && state.video === current.video && !state.live && state.duration > 0) {
    rememberProgress(current, state.time, state.duration, from)
  }
}

/** The video YouTube's player plays, shown as playing again (the page reloaded): as it was listed, if it was
 * watched here, otherwise from what the player says of it. */
function restore(state: YouTubeState, site: VideoSite): void {
  const video = state.video as string
  const watched = videoStore(site).getState().watched.find((w) => w.video.video === video)?.video
  videoStore(site).setState({
    current: watched ?? {
      video,
      title: state.title,
      channel: state.author,
      avatar: null,
      // YouTube's own picture by its id; Bilibili's videos aren't on YouTube's CDN (its cover comes with the
      // video when it's opened, and a restored one has none until then).
      thumbnail: site === 'youtube' ? `https://i.ytimg.com/vi/${video}/hqdefault.jpg` : null,
      duration: '',
      views: '',
      age: '',
      live: state.live,
    },
    upNext: null,
  })
  fetchUpNext(video, site)
}

/** Asks for `video`'s Up next, kept if it's still the video playing when it comes. */
function fetchUpNext(video: string, site: VideoSite): void {
  ask({ action: 'related', video }, site).then((answer) => {
    if (videoStore(site).getState().current?.video !== video) return
    videoStore(site).setState({ upNext: (answer.videos ?? []).filter((v) => v.video !== video) })
  })
}

const rememberedAt = { youtube: 0, bilibili: 0 }
/** How often the progress is written down, ms. */
const REMEMBER_MS = 5000

function rememberProgress(video: YouTubeVideo, time: number, duration: number, site: VideoSite): void {
  const now = Date.now()
  if (now - rememberedAt[site] < REMEMBER_MS) return
  rememberedAt[site] = now
  videoStore(site).setState((store) => ({
    watched: store.watched.map((w) => (w.video.video === video.video ? { ...w, time, duration } : w)),
  }))
}

/** The language YouTube answers in: the cabin's. */
export function setLanguage(code: string): void {
  command({ action: 'language', code })
}

/** The volume as YouTube's player should have it: none while muted. */
function heard(to = currentSite()): number {
  const { volume, muted } = videoStore(to).getState()
  return muted ? 0 : volume
}

/** Sets the volume for every video (a volume above none unmutes). */
export function setVolume(percent: number, to = currentSite()): void {
  const volume = Math.round(Math.min(100, Math.max(0, percent)))
  videoStore(to).setState({ volume, muted: volume === 0 })
  command({ action: 'volume', percent: volume }, to)
}

/** Mutes, or brings the volume back. */
export function toggleMute(): void {
  const { muted, volume } = videoStore().getState()
  // Unmuting a volume of none brings it back audible.
  videoStore().setState({ muted: !muted, volume: muted && volume === 0 ? 50 : volume })
  command({ action: 'volume', percent: heard() })
}

/** Plays `video`, full screen unless `fullScreen` is false (from where it was left, if it was watched
 * before); in `queue` (a playlist), or in the one playing if it's one of its videos. */
export function play(video: YouTubeVideo, fullScreen = true, queue?: Queue, to = currentSite()): void {
  const player = videoStore(to)
  const before = player.getState().watched.find((w) => w.video.video === video.video)
  player.setState((store) => ({
    current: video,
    playingAs: null,
    open: fullScreen || store.open,
    part: 1,
    upNext: null,
    queue: queue ?? (store.queue?.videos.some((v) => v.video === video.video) ? store.queue : null),
    watched: [
      { video, time: before?.time ?? 0, duration: before?.duration ?? 0 },
      ...store.watched.filter((w) => w.video.video !== video.video),
    ].slice(0, WATCHED_KEPT),
  }))
  loading[to] = { video: video.video, at: performance.now() }
  if (to === currentSite()) lastSeek.at = -Infinity
  // The player's own volume, captions and quality first: no video starts at YouTube's.
  const { captions, quality, rate } = player.getState()
  command({ action: 'volume', percent: heard(to) }, to)
  command({ action: 'captions', track: captions }, to)
  command({ action: 'quality', quality }, to)
  command({ action: 'rate', rate }, to)
  // Picked up where it was left, unless it was (nearly) over (a playlist plays each from its start).
  const resume = !player.getState().queue && before && before.time > 10 && before.duration - before.time > 30
  command(
    resume ? { action: 'load', video: video.video, start: before.time } : { action: 'load', video: video.video },
    to,
  )
  if (player.getState().queue) extendQueue(to)
  else fetchUpNext(video.video, to)
}

/** Plays another part of the video playing (a series' own 选集: `part` numbered from one). The page moves to
 * that part (`?p=`), so the video reported stays the same; `part` is kept for what's asked of it (danmaku). */
export function playPart(video: YouTubeVideo, part: number): void {
  videoStore().setState({ part })
  command({ action: 'load', video: video.video, part })
}

/**
 * Plays one of a series' episodes (its 选集 lists them by their own id, `ep830494`): the page goes to that
 * episode's own address, which is what Bilibili plays it by. The part's number is kept for the list's own
 * marker, and the video shown is the season the app listed (its title, cover and numbers stay the season's).
 */
export function playEpisode(episode: string, part: number): void {
  videoStore().setState((store) => ({
    part,
    // The one playing, for the list to light (the page reports the same id back once it's there).
    playingAs: episode,
    current: store.current && { ...store.current },
  }))
  // Bilibili's episode page answers with its season once it knows which one plays (`ss47836` for
  // `ep830494`, see `bilibili.js` `current()`): told here, so waiting for this episode ends on a report of
  // the season it belongs to rather than on one of another season's.
  const season = videoStore().getState().current?.video
  loading[currentSite()] = {
    video: episode,
    at: performance.now(),
    also: season && isSeason(season) ? [season] : undefined,
  }
  command({ action: 'load', video: episode })
}

/** The playlist's next videos, asked for as it nears the end of those it has. */
function extendQueue(to: VideoSite): void {
  const { queue, current } = videoStore(to).getState()
  if (!queue?.more || !current) return
  const at = queue.videos.findIndex((v) => v.video === current.video)
  if (at < queue.videos.length - 3) return
  const asked = queue.more
  // Asked once: the token is the queue's until the answer replaces it.
  videoStore(to).setState({ queue: { ...queue, more: null } })
  ask({ action: 'playlist', playlist: queue.playlist, more: asked }, to).then((answer) => {
    const now = videoStore(to).getState().queue
    if (now?.playlist !== queue.playlist) return
    const seen = new Set(now.videos.map((v) => v.video))
    const added = (answer.videos ?? []).filter((v) => !seen.has(v.video))
    videoStore(to).setState({
      queue: { ...now, videos: [...now.videos, ...added], more: answer.failed ? asked : (answer.more ?? null) },
    })
  })
}

/** The videos coming after the one playing: the playlist's next, or Up next. */
export function comingUp(store: Pick<YouTubeStore, 'queue' | 'upNext' | 'current'>): YouTubeVideo[] {
  if (!store.queue) return store.upNext ?? []
  const at = store.queue.videos.findIndex((v) => v.video === store.current?.video)
  return store.queue.videos.slice(at + 1)
}

/** The next video: the playlist's next (none past its end), or Up next's first not just watched. */
export function nextVideo(to = currentSite()): YouTubeVideo | null {
  const store = videoStore(to).getState()
  if (store.queue) return comingUp(store)[0] ?? null
  const recent = new Set(store.watched.slice(0, 5).map((w) => w.video.video))
  return store.upNext?.find((v) => !recent.has(v.video)) ?? store.upNext?.[0] ?? null
}

/** The video before this one: the playlist's, or the one watched before. */
export function previousVideo(to = currentSite()): YouTubeVideo | null {
  const { queue, current, watched } = videoStore(to).getState()
  const at = queue?.videos.findIndex((v) => v.video === current?.video) ?? -1
  if (queue && at > 0) return queue.videos[at - 1]
  return watched[1]?.video ?? null
}

/** Captions for every video: this track (on the video playing; its language after), or none. */
export function setCaptions(track: string | null): void {
  videoStore().setState({ captions: track })
  command({ action: 'captions', track })
}

/** The playback speed, for the video playing and the videos after. */
export function setRate(rate: number): void {
  videoStore().setState({ rate })
  command({ action: 'rate', rate })
}

/** The video's audio track (a dubbed one, or its original). */
export function setAudioTrack(id: string): void {
  command({ action: 'audioTrack', id })
}

/** YouTube's Stable volume, on or off (YouTube's player keeps it). */
export function setStableVolume(on: boolean): void {
  command({ action: 'stableVolume', on })
}

/** YouTube's Voice boost, on or off (YouTube's player keeps it). */
export function setVoiceBoost(on: boolean): void {
  command({ action: 'voiceBoost', on })
}

/** The picture's quality for every video (`auto`: YouTube's own choice). */
export function setQuality(quality: string): void {
  videoStore().setState({ quality })
  command({ action: 'quality', quality })
}

/**
 * Calls `place` now, and again whenever where the video goes may have moved: the CarPlay area changing (the
 * OEM strip coming or going, the window resizing) or `element` (where the video shows) changing size (each
 * at most once a frame, as size changes are told). Returns the function that stops it.
 */
export function followArea(place: () => void, element?: Element): () => void {
  place()
  const resized = new ResizeObserver(() => place())
  const area = document.querySelector('.carplay')
  if (area) resized.observe(area)
  if (element) resized.observe(element)
  window.addEventListener('resize', place)
  return () => {
    resized.disconnect()
    window.removeEventListener('resize', place)
  }
}

/** Opens the full-screen player again on the video playing; `hold`: the sidebar stays a moment first (YouTube
 * opening onto it). */
export function reopenPlayer(hold = false): void {
  if (videoStore().getState().current) videoStore().setState({ open: true, returnToPlayer: false, holdSidebar: hold })
}

/** Leaves the full-screen player for elsewhere (another screen): the video plays on, and YouTube opens on it
 * again. */
export function leavePlayer(): void {
  const to = currentSite()
  const store = videoStore(to)
  store.setState({ open: false, returnToPlayer: store.getState().current !== null, holdSidebar: false })
  // The picture stays under the page while the screen changes (the Dashboard or Home fading in over it): the
  // player's screen lets it through all over, and without it the game's own screen would show there. Then it
  // goes, unless something has placed it again since (the Dashboard's Now Playing) or the player is back.
  const placed = shows[to]
  whenTransitionEnds(() => {
    if (shows[to] === placed && !store.getState().open) command({ action: 'hide' }, to)
  })
}

/** Stops the video: paused, and no longer the video playing. */
export function stopVideo(): void {
  loading[currentSite()] = null
  // YouTube closes (it's started again for the next video): nothing plays, after a reload too.
  command({ action: 'close' })
  videoStore().setState({ current: null, open: false, returnToPlayer: false, upNext: null, queue: null })
}

/** Closes the full-screen player; the video plays on, heard. */
export function closePlayer(): void {
  videoStore().setState({ open: false, returnToPlayer: false, holdSidebar: false })
  command({ action: 'hide' })
}

/** Opens Google's sign-in for YouTube in a window on the PC's desktop. */
export function signIn(): void {
  command({ action: 'signIn' })
  // Outside WestPlay, the preview's sign-in just succeeds.
  if (!isInHost()) videoStore().setState({ account: { signedIn: true, avatar: null } })
}

/** Signs YouTube out (its cookies forgotten). */
export function signOut(): void {
  command({ action: 'signOut' })
  videoStore().setState({ account: { signedIn: false, avatar: null } })
}

/** Remembers a search (the newest first, each once). */
export function rememberSearch(query: string): void {
  const trimmed = query.trim()
  if (!trimmed) return
  videoStore().setState((store) => ({
    searches: [trimmed, ...store.searches.filter((s) => s.toLocaleLowerCase() !== trimmed.toLocaleLowerCase())].slice(
      0,
      SEARCHES_KEPT,
    ),
  }))
}

export function clearSearches(): void {
  videoStore().setState({ searches: [] })
}

/** Forgets the videos watched (Continue watching). */
export function clearWatched(): void {
  videoStore().setState({ watched: [] })
}

/** Where the video playing is now, in seconds: YouTube's last report, run on by the clock while it plays. */
export function positionNow(to = currentSite()): number {
  const { state, stateAt } = videoStore(to).getState()
  if (!state) return 0
  const run = state.state === 1 ? Math.max(0, (performance.now() - stateAt) / 1000) : 0
  return state.time + run
}

// The last seek: taps faster than YouTube reports each build on the one before.
let lastSeek = { to: 0, at: -Infinity }
/** How long a seek is where the video is, before YouTube has said so, ms. */
const SEEK_MEMORY_MS = 1500

/** Moves the video playing `seconds` on (or back), within it. */
export function seekBy(seconds: number): void {
  const { state } = videoStore().getState()
  if (!state || state.live) return
  const now = performance.now()
  const from = now - lastSeek.at < SEEK_MEMORY_MS ? lastSeek.to : positionNow()
  const to = Math.max(0, from + seconds)
  const within = state.duration > 0 ? Math.min(to, state.duration - 1) : to
  lastSeek = { to: within, at: now }
  command({ action: 'seek', seconds: within })
}

export function forgetSearch(query: string): void {
  videoStore().setState((store) => ({ searches: store.searches.filter((s) => s !== query) }))
}
