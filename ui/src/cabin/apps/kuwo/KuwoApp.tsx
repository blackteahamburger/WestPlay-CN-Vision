import { useEffect, useRef, useState, type ReactNode } from 'react'
import { postToHost } from '../../../shared/host'
import { TextField } from '../../keyboard/TextField'
import { useKeyboard } from '../../keyboard/store'
import { useText } from '../../state/text'
import { useLogin } from '../../shell/login'
import { LyricLines } from '../netease/NowPlaying'
import { type Playlist, type Song, followLayer, setVolume, useKuwo } from './kuwo'
import './kuwo.css'

const FIELD = 'kuwo-search'

/** What the app says, in its own words (the cab's own language, as the other apps do). */
const WORDS = {
  home: '推荐',
  recent: '最近播放',
  favs: '我的歌单',
  favsHint: '还没有收藏的歌：播放条上点心形，把歌收进来',
  importHint: '从酷我 App 分享出来，粘链接就能收进去',
  importOpen: '导入歌单',
  importNote: '在酷我 App 里打开歌单（或一首歌）→ 分享 → 复制链接，粘到这里',
  importPlace: '粘链接，例如 http://m.kuwo.cn/newh5app/playlist_detail/…',
  importGo: '收进来',
  favOn: '已收藏',
  favOff: '收藏这首歌',
  back: '返回',
  search: '搜索歌曲',
  searchHint: '搜索歌曲、歌手',
  loading: '正在加载…',
  failed: '音乐数据层没有响应',
  retry: '重试',
  empty: '这里还没有歌',
  playAll: '播放全部',
  songs: '首',
  more: '加载更多',
  noLyrics: '这首歌没有歌词',
  lyricsFailed: '歌词没有取到',
  blocked: '这首歌需要酷我会员，已跳过',
  blockedAll: '这里的歌都要酷我会员，换一首吧',
  signIn: '登录酷我',
  signInTitle: '登录酷我音乐',
  signOut: '退出登录',
  signedIn: '已登录',
  accountNote: '登录后可播放账号权限内的最高音质（含无损）',
  close: '关闭',
  picks: '为你推荐',
  plays: '播放',
}

// --- small glyphs -----------------------------------------------------------------------------

function Glyph({ d, size = 22 }: { d: string; size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true" fill="none">
      <path d={d} stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  )
}

const PlayGlyph = () => <Glyph d="M8 5.5v13l11-6.5z" />
const PauseGlyph = () => <Glyph d="M9 6v12M15 6v12" />
const NextGlyph = () => <Glyph d="M15 6v12l-7-6zM6 6v12" size={20} />
const PrevGlyph = () => <Glyph d="M9 6v12l7-6zM18 6v12" size={20} />
const LyricsGlyph = () => <Glyph d="M5 7h14M5 12h9M5 17h11" />
const SearchGlyph = () => <Glyph d="M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14ZM16.5 16.5 21 21" size={20} />
const BackGlyph = () => <Glyph d="m14 5-7 7 7 7" size={22} />
const CloseGlyph = () => <Glyph d="m6 6 12 12M18 6 6 18" size={22} />
const UserGlyph = () => <Glyph d="M12 4a4 4 0 1 1 0 8 4 4 0 0 1 0-8ZM5 20a7 7 0 0 1 14 0" size={20} />
const UpGlyph = () => <Glyph d="m6 14 6-6 6 6" size={22} />
const HeartGlyph = ({ filled = false }: { filled?: boolean }) => (
  <svg viewBox="0 0 24 24" width={23} height={23} aria-hidden="true" fill={filled ? 'currentColor' : 'none'}>
    <path
      d="M12 20s-7-4.4-7-9.2A4.3 4.3 0 0 1 12 7.6 4.3 4.3 0 0 1 19 10.8c0 4.8-7 9.2-7 9.2Z"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
)

function clock(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00'
  const whole = Math.floor(seconds)
  const rest = whole % 60
  return `${Math.floor(whole / 60)}:${rest < 10 ? '0' : ''}${rest}`
}

// --- the app -----------------------------------------------------------------------------------

/**
 * Kuwo Music, self-drawn: 推荐 (the site's own playlists) and 最近播放 over the page's own lists, the player at
 * the foot, and Now Playing over it (NetEase's words page, fed Kuwo's LRC). The songs come from the shared
 * layer (`netease_layer/kuwo.py`, the same process NetEase's and KuGou's apps ask), and the sound is this
 * page's own `Audio`, through the cab's speakers (`apps/cabSound.ts`).
 */
export function KuwoApp() {
  const text = useText()
  const view = useKuwo((state) => state.view)
  const back = useKuwo((state) => state.back)
  const [accountOpen, setAccountOpen] = useState(false)
  const signingIn = useLogin((state) => state.state?.app === 'kuwo')
  const [query, setQuery] = useState('')
  const typing = useKeyboard((state) => state.field?.id === FIELD)
  const stopTyping = () => useKeyboard.getState().detach(FIELD)

  useEffect(() => followLayer(), [])
  useEffect(() => {
    void useKuwo.getState().openHome()
  }, [])
  useEffect(() => {
    if (!signingIn) void useKuwo.getState().loadAccount()
  }, [signingIn])

  const search = (wanted: string) => {
    const trimmed = wanted.trim()
    if (!trimmed) return
    setQuery(trimmed)
    stopTyping()
    void useKuwo.getState().search(trimmed)
  }

  return (
    <section className="app-panel kw-app" aria-label={text.apps.kuwo}>
      <div className="kw-main">
        <div className="kw-top">
          {back.length > 0 ? (
            <button
              type="button"
              className="kw-round"
              aria-label={WORDS.back}
              onClick={() => {
                stopTyping()
                useKuwo.getState().goBack()
              }}
            >
              <BackGlyph />
            </button>
          ) : (
            <span className="kw-brand" aria-hidden="true">
              {/* 官方圆形标志的透明底 PNG（owner 2026-12-11）：原来是画出来的 ♪ 方块。 */}
              <img className="kw-brand-mark" src="/icons/westplay/kuwo-mark.png" alt="" draggable={false} />
              <span className="kw-brand-name">酷我音乐</span>
            </span>
          )}
          <nav className="kw-tabs" aria-hidden={typing}>
            <button
              type="button"
              className={view.kind === 'home' || view.kind === 'playlist' ? 'kw-tab on' : 'kw-tab'}
              tabIndex={typing ? -1 : undefined}
              onClick={() => void useKuwo.getState().openHome()}
            >
              {WORDS.home}
            </button>
            <button
              type="button"
              className={view.kind === 'recent' ? 'kw-tab on' : 'kw-tab'}
              tabIndex={typing ? -1 : undefined}
              onClick={() => useKuwo.getState().openRecent()}
            >
              {WORDS.recent}
            </button>
            <button
              type="button"
              className={view.kind === 'favs' ? 'kw-tab on' : 'kw-tab'}
              tabIndex={typing ? -1 : undefined}
              onClick={() => useKuwo.getState().openFavs()}
            >
              {WORDS.favs}
            </button>
          </nav>
          <div className="kw-search">
            <TextField
              id={FIELD}
              value={query}
              onChange={setQuery}
              onSubmit={() => search(query)}
              returnKind="search"
              hint={WORDS.searchHint}
              label={WORDS.search}
              icon={<SearchGlyph />}
            />
          </div>
          <AccountButton open={() => { stopTyping(); setAccountOpen(true) }} />
        </div>
        <div className="kw-body">
          <Page view={view} typing={typing} />
        </div>
        <PlayerBar aside={typing} />
        <BlockedNote />
      </div>
      {accountOpen && <AccountPanel close={() => setAccountOpen(false)} />}
      <ImportPanel />
      <NowPlayingView />
    </section>
  )
}

function Page({ view, typing }: { view: ReturnType<typeof useKuwo.getState>['view']; typing: boolean }) {
  if (view.kind === 'home') return <HomePage typing={typing} />
  return (
    <ListPage
      title={view.kind === 'results' ? view.query : useKuwo.getState().tracks.name}
      empty={view.kind === 'favs' ? WORDS.favsHint : WORDS.empty}
      head={view.kind === 'favs' ? <ImportButton /> : undefined}
    />
  )
}

/** 我的歌单页顶上那个按钮：按下去在 Windows 上开自己那个贴链接的窗口（车机里粘贴不方便）。 */
function ImportButton() {
  const importer = useKuwo((state) => state.importer)
  return (
    <div className="kw-import-row">
      <button
        type="button"
        className="kw-import-open"
        disabled={importer.busy}
        onClick={() => void useKuwo.getState().openImportWindow()}
      >
        {WORDS.importOpen}
      </button>
      <span className="kw-import-hint">{importer.said || WORDS.importHint}</span>
    </div>
  )
}

/** 贴链接的那个窗口：玩家在手机 App 里复制的链接，粘进来就收进 我的歌单。 */
function ImportPanel() {
  const importer = useKuwo((state) => state.importer)
  if (!importer.open) return null
  const set = (fields: Partial<typeof importer>) => useKuwo.getState().setImport(fields)
  return (
    <div className="kw-login kw-import-win" role="dialog" aria-label={WORDS.importOpen}>
      <div className="kw-login-card kw-import-card">
        <div className="kw-login-head">
          <h2>{WORDS.importOpen}</h2>
          <button type="button" className="kw-round" aria-label={WORDS.close} onClick={() => set({ open: false, link: '', said: '' })}>
            <CloseGlyph />
          </button>
        </div>
        <p className="kw-login-note">{WORDS.importNote}</p>
        <input
          className="kw-field"
          value={importer.link}
          spellCheck={false}
          autoFocus
          placeholder={WORDS.importPlace}
          onChange={(event) => set({ link: event.target.value, said: '' })}
          onKeyDown={(event) => {
            if (event.key === 'Enter') void useKuwo.getState().importPlaylist()
          }}
        />
        <button
          type="button"
          className="kw-login-go"
          disabled={importer.busy}
          onClick={() => void useKuwo.getState().importPlaylist()}
        >
          {importer.busy ? WORDS.loading : WORDS.importGo}
        </button>
        <p className={importer.said ? 'kw-login-said' : 'kw-login-said quiet'}>{importer.said || ''}</p>
      </div>
    </div>
  )
}

/** 推荐: the site's own playlists, a grid of covers. */
function HomePage({ typing }: { typing: boolean }) {
  const picks = useKuwo((state) => state.picks)
  const loading = useKuwo((state) => state.loading)
  const failed = useKuwo((state) => state.failed)
  if (failed) return <Failed />
  if (loading && picks.length === 0) return <p className="kw-note">{WORDS.loading}</p>
  return (
    <div className={typing ? 'kw-home away' : 'kw-home'}>
      <h2 className="kw-section">{WORDS.picks}</h2>
      <div className="kw-grid">
        {picks.map((pick) => (
          <PlaylistCard key={pick.id} pick={pick} />
        ))}
      </div>
    </div>
  )
}

function PlaylistCard({ pick }: { pick: Playlist }) {
  return (
    <button type="button" className="kw-card" onClick={() => void useKuwo.getState().openPlaylist(pick)}>
      <span className="kw-card-cover">
        {pick.picture ? <img src={pick.picture} alt="" draggable={false} loading="lazy" /> : <span className="kw-blank">♪</span>}
        <span className="kw-card-plays">
          <PlayGlyph />
          {count(pick.plays)}
        </span>
      </span>
      <span className="kw-card-name">{pick.name}</span>
      <span className="kw-card-meta">
        {pick.trackCount} {WORDS.songs}
        {pick.creator ? ` · ${pick.creator}` : ''}
      </span>
    </button>
  )
}

/** A page of songs: a playlist's, the search's, or 最近播放's. */
function ListPage({ title, empty, head }: { title: string; empty: string; head?: ReactNode }) {
  const tracks = useKuwo((state) => state.tracks)
  const loading = useKuwo((state) => state.loading)
  const failed = useKuwo((state) => state.failed)
  if (failed) return <Failed />
  const playAll = () => useKuwo.getState().play(tracks.songs, 0, tracks.name || title)
  return (
    <div className="kw-list-page">
      <div className="kw-list-head">
        <span className="kw-list-cover">
          {tracks.picture ? <img src={tracks.picture} alt="" draggable={false} /> : <span className="kw-blank">♪</span>}
        </span>
        <div className="kw-list-text">
          <h2>{tracks.name || title}</h2>
          <p>
            {tracks.songs.length} {WORDS.songs}
            {loading ? ` · ${WORDS.loading}` : ''}
          </p>
          {tracks.songs.length > 0 && (
            <button type="button" className="kw-play-all" onClick={playAll}>
              <PlayGlyph />
              {WORDS.playAll}
            </button>
          )}
        </div>
      </div>
      {head}
      {tracks.songs.length === 0 && !loading ? <p className="kw-note">{empty}</p> : null}
      <ol className="kw-rows">
        {tracks.songs.map((song, index) => (
          <SongRow key={`${song.id}-${index}`} song={song} index={index} />
        ))}
      </ol>
      {tracks.more ? (
        <button type="button" className="kw-more" disabled={tracks.loading} onClick={() => void useKuwo.getState().nextPage()}>
          {tracks.loading ? WORDS.loading : WORDS.more}
        </button>
      ) : null}
    </div>
  )
}

function SongRow({ song, index }: { song: Song; index: number }) {
  const tracks = useKuwo((state) => state.tracks)
  const playing = useKuwo((state) => {
    const playback = state.playback
    const track = playback ? playback.tracks[playback.index] : undefined
    return state.sound === 'playing' && track?.id === song.id
  })
  return (
    <li className={playing ? 'kw-row on' : 'kw-row'}>
      <button type="button" className="kw-row-hit" onClick={() => useKuwo.getState().play(tracks.songs, index, tracks.name)}>
        <span className="kw-row-num">{String(index + 1).padStart(2, '0')}</span>
        <span className="kw-row-text">
          <strong>
            {song.name}
            {song.vip ? <em className="kw-vip">VIP</em> : null}
            {song.lossless ? <em className="kw-sq">SQ</em> : null}
          </strong>
          <small>{song.artists.join(' / ')}</small>
        </span>
        <span className="kw-row-time">{clock(song.duration)}</span>
      </button>
    </li>
  )
}

function Failed() {
  return (
    <div className="kw-failed">
      <p>{WORDS.failed}</p>
      <button type="button" onClick={() => void useKuwo.getState().reload()}>
        {WORDS.retry}
      </button>
    </div>
  )
}

// --- the bar at the foot ------------------------------------------------------------------------

function PlayerBar({ aside }: { aside: boolean }) {
  const playback = useKuwo((state) => state.playback)
  const sound = useKuwo((state) => state.sound)
  const position = useKuwo((state) => state.position)
  const duration = useKuwo((state) => state.duration)
  const quality = useKuwo((state) => state.quality)
  const song = playback ? playback.tracks[playback.index] : undefined
  if (!playback || !song) {
    return (
      <div className={aside ? 'kw-foot away' : 'kw-foot empty'}>
        <p>酷我音乐 · 为你推荐</p>
      </div>
    )
  }
  const share = duration > 0 ? Math.min(1, position / duration) : 0
  return (
    <div className={aside ? 'kw-foot away' : 'kw-foot'}>
      <button type="button" className="kw-foot-song" onClick={() => useKuwo.getState().setNow(true)}>
        <span className="kw-foot-cover">
          {song.picture ? (
            <img src={song.picture} alt="" draggable={false} onError={() => void useKuwo.getState().fixCover(song)} />
          ) : (
            <span className="kw-blank">♪</span>
          )}
        </span>
        <span className="kw-foot-text">
          <strong>
            {song.name}
            {quality ? <em className="kw-quality">{quality}</em> : null}
          </strong>
          <small>{song.artists.join(' / ')}</small>
        </span>
      </button>
      <div className="kw-foot-controls">
        <button type="button" className="kw-foot-button" aria-label="上一首" onClick={() => useKuwo.getState().previousSong()}>
          <PrevGlyph />
        </button>
        <button
          type="button"
          className="kw-foot-play"
          aria-label={playback.playing ? '暂停' : '播放'}
          onClick={() => useKuwo.getState().toggle()}
        >
          {sound === 'loading' ? <span className="kw-spin" /> : playback.playing ? <PauseGlyph /> : <PlayGlyph />}
        </button>
        <button type="button" className="kw-foot-button" aria-label="下一首" onClick={() => useKuwo.getState().nextSong()}>
          <NextGlyph />
        </button>
      </div>
      <Bar position={position} duration={duration} share={share} />
      <FavButton songId={song.id} />
      <button type="button" className="kw-foot-lyric" aria-label="歌词" onClick={() => useKuwo.getState().setNow(true)}>
        <LyricsGlyph />
      </button>
    </div>
  )
}

function FavButton({ songId, big = false }: { songId: string; big?: boolean }) {
  const kept = useKuwo((state) => state.favs.some((each) => each.id === songId))
  return (
    <button
      type="button"
      className={`${big ? 'kw-now-side' : 'kw-foot-heart'}${kept ? ' on' : ''}`}
      aria-label={kept ? WORDS.favOn : WORDS.favOff}
      aria-pressed={kept}
      onClick={() => useKuwo.getState().toggleFav()}
    >
      <HeartGlyph filled={kept} />
    </button>
  )
}

function Bar({ position, duration, share }: { position: number; duration: number; share: number }) {
  const box = useRef<HTMLDivElement>(null)
  const seekAt = (clientX: number) => {
    const rect = box.current?.getBoundingClientRect()
    if (!rect || duration <= 0) return
    const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width))
    useKuwo.getState().seek(ratio * duration)
  }
  return (
    <div className="kw-bar">
      <span className="kw-bar-time">{clock(position)}</span>
      <div
        ref={box}
        className="kw-bar-track"
        role="slider"
        aria-label="播放进度"
        aria-valuemin={0}
        aria-valuemax={Math.round(duration)}
        aria-valuenow={Math.round(position)}
        tabIndex={-1}
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId)
          seekAt(event.clientX)
        }}
        onPointerMove={(event) => {
          if (event.buttons === 1) seekAt(event.clientX)
        }}
      >
        <span className="kw-bar-fill" style={{ width: `${share * 100}%` }} />
        <span className="kw-bar-knob" style={{ left: `${share * 100}%` }} />
      </div>
      <span className="kw-bar-time">{clock(duration)}</span>
    </div>
  )
}

function BlockedNote() {
  const blocked = useKuwo((state) => state.blocked)
  const blockedAll = useKuwo((state) => state.blockedAll)
  return blocked ? (
    <p className="kw-toast" role="status">
      {blockedAll ? WORDS.blockedAll : `${WORDS.blocked} · ${blocked}`}
    </p>
  ) : null
}

// --- the account --------------------------------------------------------------------------------

function AccountButton({ open }: { open(): void }) {
  const account = useKuwo((state) => state.account)
  return (
    <button
      type="button"
      className={account.signedIn ? 'kw-account on' : 'kw-account'}
      aria-label={account.signedIn ? account.nickname || WORDS.signedIn : WORDS.signIn}
      onClick={() => {
        if (account.signedIn) open()
        else postToHost({ type: 'kuwoSignIn' })
      }}
    >
      {account.signedIn ? (
        <span className="kw-account-face">
          {account.avatar ? <img src={account.avatar} alt="" draggable={false} /> : <span>{account.nickname.slice(0, 1) || '我'}</span>}
        </span>
      ) : <UserGlyph />}
    </button>
  )
}

function AccountPanel({ close }: { close(): void }) {
  const account = useKuwo((state) => state.account)
  if (!account.signedIn) return null
  return (
    <div className="kw-login" role="dialog" aria-label={WORDS.signInTitle}>
      <div className="kw-login-card">
        <div className="kw-login-head">
          <h2>{account.nickname || WORDS.signedIn}</h2>
          <button type="button" className="kw-round" aria-label={WORDS.close} onClick={close}>
            <CloseGlyph />
          </button>
        </div>
        <div className="kw-login-in">
          <p className="kw-login-note">
            {WORDS.signedIn}
            {account.userId ? ` · ${account.userId}` : ''}
          </p>
          <p className="kw-login-note">{WORDS.accountNote}</p>
          <button type="button" className="kw-login-go plain" onClick={() => {
            close()
            void useKuwo.getState().signOutAccount()
          }}>
            {WORDS.signOut}
          </button>
        </div>
      </div>
    </div>
  )
}

// --- the full player, over the app ---------------------------------------------------------------

function NowPlayingView() {
  const open = useKuwo((state) => state.nowOpen)
  const playback = useKuwo((state) => state.playback)
  const sound = useKuwo((state) => state.sound)
  const position = useKuwo((state) => state.position)
  const duration = useKuwo((state) => state.duration)
  const words = useKuwo((state) => state.words)
  const wordsFor = useKuwo((state) => state.wordsFor)
  const wordsFailed = useKuwo((state) => state.wordsFailed)
  const volume = useKuwo((state) => state.volume)
  const quality = useKuwo((state) => state.quality)
  const song = playback ? playback.tracks[playback.index] : undefined

  if (!open || !playback || !song) return null
  const mine = wordsFor === song.id ? words : null
  const share = duration > 0 ? Math.min(1, position / duration) : 0
  return (
    <div className="kw-now">
      <div
        className="kw-now-backdrop"
        style={song.picture ? { backgroundImage: `url(${song.picture})` } : undefined}
        aria-hidden="true"
      />
      <div className="kw-now-inner">
        <div className="kw-now-left">
          <div className="kw-now-head">
            <span className="kw-now-cover">
              {song.picture ? (
                <img src={song.picture} alt="" draggable={false} onError={() => void useKuwo.getState().fixCover(song)} />
              ) : (
                <span className="kw-blank">♪</span>
              )}
            </span>
            <div className="kw-now-text">
              <h2>{song.name}</h2>
              <p>{song.artists.join(' / ')}</p>
              <small>
                {song.album}
                {quality ? <em className="kw-quality">{quality}</em> : null}
              </small>
            </div>
          </div>
          <Bar position={position} duration={duration} share={share} />
          <div className="kw-now-controls">
            <button type="button" className="kw-now-side" aria-label="上一首" onClick={() => useKuwo.getState().previousSong()}>
              <PrevGlyph />
            </button>
            <button
              type="button"
              className="kw-now-play"
              aria-label={playback.playing ? '暂停' : '播放'}
              onClick={() => useKuwo.getState().toggle()}
            >
              {sound === 'loading' ? <span className="kw-spin" /> : playback.playing ? <PauseGlyph /> : <PlayGlyph />}
            </button>
            <button type="button" className="kw-now-side" aria-label="下一首" onClick={() => useKuwo.getState().nextSong()}>
              <NextGlyph />
            </button>
            <FavButton songId={song.id} big />
          </div>
          <div className="kw-now-volume">
            <button type="button" className="kw-now-side" aria-label="收起" onClick={() => useKuwo.getState().setNow(false)}>
              <UpGlyph />
            </button>
            <input
              type="range"
              min={0}
              max={1}
              step={0.01}
              value={volume}
              aria-label="音量"
              onChange={(event) => setVolume(Number(event.target.value))}
            />
            <span className="kw-now-volume-num">{Math.round(volume * 100)}</span>
          </div>
        </div>
        <div className="kw-now-words">
          {/* The words are NetEase's own page (`.ne-app`'s scope, netease.css), fed Kuwo's LRC. */}
          <div className="ne-app kw-lyrics-shell">
            {mine ? (
              <LyricLines key={song.id} words={mine} position={position} onSeek={(seconds) => useKuwo.getState().seek(seconds)} />
            ) : (
              <div className="ne-lyrics-card note">
                <p>{wordsFailed ? WORDS.lyricsFailed : WORDS.noLyrics}</p>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  )
}

/** 12345 → 1.2万 (the app's own counts, as the site writes them). */
function count(plays: number): string {
  if (!plays || plays < 0) return '0'
  if (plays < 10000) return String(plays)
  return `${(plays / 10000).toFixed(1)}万`
}
