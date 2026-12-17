//! QQ Music: WestPlay's own QQ Music home (`ui/src/cabin/apps/qq`), backed by a hidden WebView whose
//! script (`qq_music.js`) fetches the local QQ middle layer (L-1124/QQMusicApi on 127.0.0.1:8080) and answers
//! the app's questions. The login credential lives in the middle layer's account pool: nothing of the account
//! passes through WestPlay or this page; what comes out is only what the app shows (names, covers, what plays).
//!
//! This is the read-only slice first: home (recommend playlists + new songs), search, a playlist's page and
//! lyrics. Playing (stream URLs through the pool credential, an `<audio>` element here) lands in a later slice.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::speakers::{Equalizer, Head, Speaker};
use crate::webview::{self, OffscreenWebView, Stage};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;

/// The session's file, beside the page's profile (`data_dir/webview2-qq-music/session`): the cookie
/// string the sign-in window gave, kept across starts.
const SESSION_FILE: &str = "session";


/// The player's volume kept last run (`data_dir/webview2-qq-music/volume`): a share of full
/// loudness, 0 to 1. The page's own storage can't keep it (its document has no origin), and a
/// player who set the volume once doesn't mean to set it at every start (owner 2026-11-16).
const VOLUME_FILE: &str = "volume";

/// The volume kept last run (`None`: none, or unreadable).
fn read_volume(user_data: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(user_data.join(VOLUME_FILE)).ok()?;
    let share = text.trim().parse::<f64>().ok()?;
    (0.0..=1.0).contains(&share).then_some(share)
}

/// Keeps `share` for the next start.
fn write_volume(user_data: &Path, share: f64) {
    if !(0.0..=1.0).contains(&share) {
        return;
    }
    let path = user_data.join(VOLUME_FILE);
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if let Err(error) = std::fs::write(&path, format!("{share}")) {
        crate::log!("[qq music] couldn't keep the volume: {error}");
    }
}

/// The cookie string kept last run (`None`: none, or unreadable).
fn read_session(user_data: &Path) -> Option<String> {
    let text = std::fs::read_to_string(user_data.join(SESSION_FILE)).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Keeps `cookies` for the next start.
fn write_session(user_data: &Path, cookies: &str) {
    let path = user_data.join(SESSION_FILE);
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if let Err(error) = std::fs::write(&path, cookies) {
        crate::log!("[qq music] couldn't keep the session: {error}");
    }
}

/// What the cabin page asks of QQ Music (`qqMusic` in ui/src/shared/host.ts).
#[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Command {
    /// Run (hidden).
    Start,
    /// A question for QQ Music, answered with the same `id`.
    Ask {
        id: u32,
        question: Question,
    },
    /// Play an album/playlist/song (`id`), or a list of songs (`songs`), from the song at `index`.
    Play {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        songs: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shuffle: Option<bool>,
        /// What `id` names: a playlist (its number), an album or a singer (a base62 mid). The page's
        /// own route for each (`songsOfList` in qq_music.js).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
    },
    Pause,
    Next,
    Previous,
    Seek {
        seconds: f64,
    },
    /// The player's volume, 0 to 100. `transient`: a fade's (the cab's own quiet), not the player's
    /// choice of it — the host keeps only the latter for the next start.
    Volume {
        percent: f64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        transient: bool,
    },
    Shuffle {
        on: bool,
    },
    Repeat {
        mode: Repeat,
    },
    /// A song of the queue, `offset` songs after the one playing.
    Jump {
        offset: u32,
    },
    /// A song favourited (`on`), or not.
    Favorite {
        id: String,
        on: bool,
    },
    /// A playlist or song added to the library.
    Add {
        id: String,
    },
    /// Open the site's own sign-in window on the desktop (handled by the host, not the hidden page).
    SignIn,
    /// Its own sign-out window, and its player forgetting the account (the host's too: `lib.rs`'s
    /// sign-out block closes the page, clears the kept session, and starts a fresh one on the cleared
    /// profile). Asked for by the app's own bar (owner 2026-11-28), as Apple Music's account button is
    /// (`weblogin.rs`'s `QQ_MUSIC_OUT`).
    SignOut,
}

impl Command {
    /// For the page (all but the host's own: running, and the two sign-in/-out windows).
    fn for_page(&self) -> bool {
        !matches!(self, Command::Start | Command::SignIn | Command::SignOut)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    Off,
    All,
    One,
}

/// What the Music app asks QQ Music.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "ask", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Question {
    /// Home: recommend playlist wall and new songs.
    Home,
    /// The official charts (官方歌单): each group's own lists, named and pictured.
    Top,
    Search {
        query: String,
    },
    /// A playlist's, artist's or album's page (`collection`).
    Collection {
        id: String,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        by: Option<String>,
        #[serde(default)]
        image: Option<String>,
    },
    /// A song's words (its `mid`).
    Lyrics {
        id: String,
    },
}

impl Question {
    /// Keep only what may reach a middle-layer address: a search's free text (newlines stripped), a playlist
    /// id or a song `mid` (letters, digits, `-`, `.`); anything else is left out.
    fn checked(self) -> Self {
        match self {
            Question::Search { query } => Question::Search {
                query: query
                    .chars()
                    .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
                    .take(80)
                    .collect(),
            },
            Question::Collection { id, kind, name, by, image } => Question::Collection {
                id: id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')).take(64).collect(),
                kind,
                name,
                by,
                image,
            },
            Question::Lyrics { id } => Question::Lyrics {
                id: id.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')).take(40).collect(),
            },
            other => other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Album,
    Playlist,
    Artist,
    Station,
    Song,
    Curator,
    Folder,
    /// A chart of the official lists (the app's 官方歌单: qq_music.js's `chartItem`).
    Top,
}

/// A card or row: what it is, its name, who it's by, its note, its cover and the cover's colour.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub wide: Option<String>,
    pub color: String,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub live: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
}

/// A song: its name, artist, album (and their pages), cover, length (seconds), number on its album.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub artist_id: Option<String>,
    #[serde(default)]
    pub image: Option<String>,
    pub color: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub number: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    Hero,
    Shelf,
    Recent,
    Songs,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Section {
    #[serde(default)]
    pub title: String,
    pub style: Style,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub songs: Vec<Track>,
}

/// Home or a category: its sections, in order.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Page {
    #[serde(default)]
    pub sections: Vec<Section>,
}

/// A playlist's page.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Collection {
    pub item: Item,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Favoured playlists (the "Mine" page's saved playlists).
    #[serde(default)]
    pub playlists: Vec<Item>,
}

/// A search's results.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Results {
    #[serde(default)]
    pub top: Vec<Item>,
    #[serde(default)]
    pub songs: Vec<Track>,
    #[serde(default)]
    pub artists: Vec<Item>,
    #[serde(default)]
    pub albums: Vec<Item>,
    #[serde(default)]
    pub playlists: Vec<Item>,
    #[serde(default)]
    pub stations: Vec<Item>,
}

/// QQ Music's answer to the app's question `answer` (its id), under the question's name; `failed` when the
/// middle layer didn't answer.
#[derive(Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Answer {
    #[serde(rename(serialize = "id"))]
    pub answer: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<Page>,
    /// The official charts (a `Top` question's answer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<Page>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<Results>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<crate::lyrics::Lyrics>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// Why the question failed, as the page says it (it sends the site's own error with `failed`): kept
    /// for the log only — the app shows nothing of it, and the page's console doesn't reach `app.log`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// Where a song plays from (as the app asked for it).
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Context {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub kind: Kind,
}

/// What QQ Music plays: the song, where from, how far (seconds), the options, the volume and the songs to come.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Playback {
    #[serde(default)]
    pub track: Option<Track>,
    #[serde(default)]
    pub context: Option<Context>,
    pub playing: bool,
    #[serde(default)]
    pub loading: bool,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub preview: bool,
    #[serde(default)]
    pub shuffle: bool,
    pub repeat: Repeat,
    #[serde(default)]
    pub volume: Option<f64>,
    /// The player's own choice of the volume (a fade lowering `volume` isn't one): what the host
    /// keeps for the next start (VOLUME_FILE).
    #[serde(default)]
    pub chosen: Option<f64>,
    /// The tier of the file that really plays (`"HQ"` 320 k, `"SQ"` lossless, empty the plain 128 k):
    /// its own name says so, and the app marks what it hears (owner 2026-12-11).
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub next: Vec<Track>,
}

/// Whether the page is signed in (the pool credential, reported by the page) and playing.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub signed_in: bool,
    pub playing: bool,
    #[serde(default)]
    pub avatar: Option<String>,
}

/// What the page is told of the truck's own speakers and the cab around them (`cab_sound.js`):
/// each as it changes, and kept to tell a page that loaded anew (`Told`).
#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Cab {
    /// The truck's speakers (none: its sound plays as it is), placed around the driver's head.
    Speakers {
        speakers: Option<Vec<Speaker>>,
    },
    /// The driver's head as the game has it (`cab_sound.js` places the speakers around it).
    Head {
        #[serde(flatten)]
        head: Head,
    },
    /// Whether the camera is outside the cab, and how far from it: the sound muffled then, as through
    /// the cab's walls.
    Outside {
        on: bool,
        distance: f32,
    },
    /// The player's tone (the cab's Settings › Sound): bass, mid and treble, dB each.
    Equalizer {
        #[serde(flatten)]
        equalizer: Equalizer,
    },
    /// The music's spectrum wanted (the cab's Equalizer open) or not: the page says it as it plays.
    Spectrum {
        on: bool,
    },
}

/// What the page was told last of the cab: sent again to a page that loaded anew (the speakers, the
/// head, the camera, the tone and the spectrum kept, in `messages` for that).
#[derive(Default)]
struct Told {
    speakers: Option<Option<Vec<Speaker>>>,
    head: Option<Head>,
    camera: Option<(bool, f32)>,
    equalizer: Option<Equalizer>,
    spectrum: Option<bool>,
    messages: [Option<String>; 5],
}

#[derive(Debug, PartialEq)]
pub enum Report {
    State(State),
    Answer(Box<Answer>),
    /// What plays (`None`: nothing).
    Playback(Option<Box<Playback>>),
}

pub struct QqMusic {
    view: OffscreenWebView,
    pending: RefCell<Vec<Report>>,
    /// Whether its page last said the account is signed in (`None`: it hasn't said yet this
    /// run). The reports below are taken each pass, so the answer is kept here as well, for the
    /// companion's accounts page to ask (`signed_in`).
    signed_in: Cell<Option<bool>>,
    /// The app's questions not answered yet: asked again as the page is ready anew.
    unanswered: RefCell<Unanswered>,
    /// Persisted session cookie waiting for the hidden page to finish loading, then handed to it.
    restore_cookie: RefCell<Option<String>>,
    /// Where the page's profile lives (the session's file is there too).
    user_data: PathBuf,
    /// The volume last written (a fade sends many, and the page reports one every tick: only a new
    /// one reaches the file).
    last_volume: RefCell<Option<f64>>,
    /// What the page was told last of the cab (the truck's speakers, the head, the camera, the tone).
    told: RefCell<Told>,
}

/// Questions asked of the page, by id, until answered (the latest `MOST`: the app gives up on older ones).
#[derive(Debug, Default)]
struct Unanswered(BTreeMap<u32, String>);

impl Unanswered {
    const MOST: usize = 32;

    fn asked(&mut self, id: u32, sent: String) {
        self.0.insert(id, sent);
        while self.0.len() > Self::MOST {
            self.0.pop_first();
        }
    }

    fn answered(&mut self, id: u32) {
        self.0.remove(&id);
    }

    /// What to ask again, oldest first.
    fn all(&self) -> Vec<String> {
        self.0.values().cloned().collect()
    }
}

impl QqMusic {
    /// Opens the QQ Music hidden page in a WebView of `stage`'s frame (`width` x `height`).
    pub fn start(
        stage: &Stage,
        width: u32,
        height: u32,
        user_data: &Path,
    ) -> Result<Self, webview::Error> {
        let view = OffscreenWebView::new(stage, width, height, user_data)?;
        view.log_as("qq music")?;
        view.show(false)?;
        stage.add(&view, false)?;
        // The site's own page is heavy and none of it is looked at: `qq_quiet.js` stops its
        // animation, its videos and its pictures, which kept a GPU pass going on the same card the
        // game's cab screen is drawn on (owner 2026-11-26).
        view.add_startup_script(include_str!("qq_quiet.js"))?;

        // The truck speakers' sound first: the page's script makes its own of it (`cab_sound.js`).
        view.add_startup_script(concat!(include_str!("cab_sound.js"), "\n", include_str!("qq_music.js")))?;
        // A page *on* y.qq.com, not the site's own page: what the script here needs is the site's
        // origin and its cookie, and `robots.txt` — 336 bytes of text, no scripts, no pictures — has
        // both and nothing else.
        //
        // A blank document (`NavigateToString`) has no origin: the browser refuses every cross-origin
        // answer and sends no cookie with one, which is why the middle layer existed at all. The
        // site's own home page (`https://y.qq.com/`) gave the origin, but it came with the whole
        // site: its own scripts fetching its feed, its banners, its player and its videos, all of it
        // on the same browser, the same network and the same card as the questions this script asks.
        // Measured 2026-11-27 with the site's page loaded: `Home` answered 52 s after it, `Collection`
        // 22 s — the app's own timeout came first, and the cab showed "载入失败" — while the same
        // questions asked before that page finished loading came back in a second. robots.txt leaves
        // nothing to compete with, and the origins and CORS rules are the site's own either way.
        view.navigate("https://y.qq.com/robots.txt")?;
        Ok(Self {
            view,
            pending: RefCell::new(Vec::new()),
            signed_in: Cell::new(None),
            unanswered: RefCell::default(),
            user_data: user_data.to_owned(),
            last_volume: RefCell::new(read_volume(user_data)),
            told: RefCell::default(),
            // The session the sign-in window gave last run, kept in a file beside the page's own
            // profile: the hidden page's document has no origin (`NavigateToString`), so its own
            // localStorage refuses every write, and the credential would be lost at every start
            // (owner 2026-11-16: signed in again each time).
            restore_cookie: RefCell::new(read_session(user_data)),
        })
    }

    /// Its WebView2 environment, shared with the sign-in window on the same profile folder.
    pub fn environment(&self) -> &ICoreWebView2Environment {
        self.view.environment()
    }

    /// The truck's speakers (none: its sound plays as it is), the driver's head, and whether the
    /// camera is outside the cab and how far (metres; 0: not known): the page is told each as it
    /// changes, the camera when it goes in or out or a quarter metre further, the tone as it's set
    /// and the spectrum as it's wanted. This page's sound is its own `<audio>` (`cab_sound.js` takes
    /// it into the browser's graph), so the speakers are what shape it.
    pub fn cab(
        &self,
        speakers: Option<&[Speaker]>,
        head: Head,
        outside: bool,
        distance: f32,
        equalizer: Equalizer,
        spectrum: bool,
    ) -> windows::core::Result<()> {
        let mut told = self.told.borrow_mut();
        // The head first: the speakers' loudness is set from where it is as they're placed.
        if told.head != Some(head) && head.is_sound() {
            told.head = Some(head);
            let message = serde_json::to_string(&Cab::Head { head }).unwrap_or_default();
            told.messages[1] = Some(message.clone());
            self.post_script(&message)?;
        }
        if told.speakers.as_ref().map(Option::as_deref) != Some(speakers) {
            let speakers = speakers.map(<[_]>::to_vec);
            told.speakers = Some(speakers.clone());
            let message = serde_json::to_string(&Cab::Speakers { speakers }).unwrap_or_default();
            told.messages[0] = Some(message.clone());
            self.post_script(&message)?;
        }
        let camera = (outside, if outside { (distance * 4.0).round() / 4.0 } else { 0.0 });
        if told.camera != Some(camera) && camera.1.is_finite() {
            told.camera = Some(camera);
            let message = serde_json::to_string(&Cab::Outside { on: camera.0, distance: camera.1 })
                .unwrap_or_default();
            told.messages[2] = Some(message.clone());
            self.post_script(&message)?;
        }
        if told.equalizer != Some(equalizer) {
            told.equalizer = Some(equalizer);
            let message = serde_json::to_string(&Cab::Equalizer { equalizer }).unwrap_or_default();
            told.messages[3] = Some(message.clone());
            self.post_script(&message)?;
        }
        if told.spectrum != Some(spectrum) {
            told.spectrum = Some(spectrum);
            let message = serde_json::to_string(&Cab::Spectrum { on: spectrum }).unwrap_or_default();
            told.messages[4] = Some(message.clone());
            self.post_script(&message)?;
        }
        Ok(())
    }

    pub fn command(&self, command: &Command) -> windows::core::Result<()> {
        match command {
            Command::Ask { id, question } => {
                let checked = Command::Ask { id: *id, question: question.clone().checked() };
                let sent = serde_json::to_string(&checked).unwrap_or_default();
                self.unanswered.borrow_mut().asked(*id, sent.clone());
                self.post_script(&sent)
            }
            _ if command.for_page() => {
                let posted = self.post_script(&serde_json::to_string(command).unwrap_or_default());
                crate::log!("[qq music] posted {command:?} -> {posted:?}");
                posted
            }
            _ => Ok(()),
        }
    }

    /// Hand the sign-in window's captured cookie string to the hidden page, and put it in the page's
    /// own cookie jar.
    pub fn apply_cookies(&self, cookies: &str) -> windows::core::Result<()> {
        // Kept for the next start (the page's own localStorage can't: its document has no origin).
        // The pending copy is cleared by whoever took it (`take_reports`'s Ready branch, which is
        // holding the borrow): clearing it here again would be a second mutable borrow of the same
        // `RefCell`, which panics (the start that crashed as soon as a session was kept).
        write_session(&self.user_data, cookies);
        // The cookies go into this page's own jar too, not only to the page as a string: it asks the
        // site's API with `credentials: 'include'`, and only a cookie the browser holds is one the
        // request actually carries (a script can't set the `Cookie` header). The page's copy is what
        // tells it the names `document.cookie` hides (`uin` is `HttpOnly` on the site); the jar is
        // what the site answers with. Without the jar every account's question went out as nobody's,
        // and "我的" — asked with `uin: '0'` when the number came back empty — was answered `80030`
        // and couldn't load at all (2026-11-27).
        let year = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|now| now.as_secs_f64() + 365.0 * 86_400.0)
            .unwrap_or(-1.0);
        let parsed: Vec<webview::Cookie> = cookies
            .split(';')
            .filter_map(|pair| {
                let (name, value) = pair.trim().split_once('=')?;
                let name = name.trim();
                (!name.is_empty()).then(|| webview::Cookie {
                    name: name.to_owned(),
                    value: value.to_owned(),
                    // `.qq.com`: the page (`y.qq.com`) and the API it asks (`c.y.qq.com`,
                    // `u.y.qq.com`) are each under it, so one cookie answers for all three.
                    domain: ".qq.com".to_owned(),
                    path: "/".to_owned(),
                    expires: year,
                    // Not `HttpOnly`: the page's own script reads them as well (`document.cookie`,
                    // which is how `cookieValue` finds the account's number).
                    http_only: false,
                    secure: true,
                    session: false,
                    // `None` (0): the API's own hosts are the same site as the page, so nothing
                    // here is a cross-site request to be refused.
                    same_site: 0,
                })
            })
            .collect();
        if let Err(error) = self.view.add_cookies(&parsed) {
            crate::log!("[qq music] couldn't put the session's cookies in the page's jar: {error}");
        }
        // The string is a snapshot, and a snapshot can be half a login: without the account's own
        // `uin`/`qm_keyst` the site reads every one of its pages as anonymous, and the write it
        // answers with `500026` looks like a signature's fault (2026-12-01). Said here, where the
        // string arrives, so a half one isn't quietly taken for a sign-in.
        let names: Vec<&str> = cookies
            .split(';')
            .filter_map(|pair| pair.trim().split_once('=').map(|(name, value)| (name.trim(), value.trim())))
            .filter(|(name, value)| !name.is_empty() && !value.is_empty())
            .map(|(name, _)| name)
            .collect();
        let missing: Vec<&str> = {
            let has = |name: &str| names.contains(&name);
            // A QQ number's login names the account `uin`; a WeChat one (`微信扫码`) names it
            // `wxuin`/`wxopenid` and never sets `uin` — a whole session either way (2026-12-07).
            let mut missing: Vec<&str> = Vec::new();
            if !has("uin") && !has("wxuin") {
                missing.push("uin (nor wxuin)");
            }
            if !has("qm_keyst") && !has("qqmusic_key") {
                missing.push("qm_keyst");
            }
            if !has("login_type") && !has("tmeLoginType") {
                missing.push("login_type");
            }
            if !has("psrf_qqopenid") && !has("wxopenid") {
                missing.push("psrf_qqopenid (nor wxopenid)");
            }
            missing
        };
        if !missing.is_empty() {
            crate::log!(
                "[qq music] the kept session is half a login: no {}",
                missing.join(", ")
            );
        }
        let message = serde_json::json!({ "action": "credential", "cookies": cookies }).to_string();
        self.post_script(&message)
    }

    /// Signs out: the kept session goes, and the page forgets the account it had (the cookie and the
    /// credential pairs made from it), so what it asks from now on isn't the account's. The companion's
    /// One message to the page, through its own `window.westplayRun` (`ExecuteScript`).
    ///
    /// The page is a whole site of the site's own now (`y.qq.com`, not `NavigateToString`'s blank
    /// document), and the site's own scripts bring their own `chrome.webview` handlers with them:
    /// a message posted to the event those handlers live on was never seen (the log showed the
    /// app's first questions arriving, then nothing at all answering them). Bilibili's page is
    /// reached this way for the same reason (`bilibili.rs`'s `pass_script`).
    ///
    /// `post_json` is kept for what a page without the function still needs: it is tried first,
    /// and the script is the way in when that page has one.
    fn post_script(&self, message: &str) -> windows::core::Result<()> {
        let script = format!(
            "window.westplayRun && window.westplayRun({});",
            serde_json::to_string(message).expect("a string is JSON")
        );
        self.view.execute_script(&script)
    }

    /// Log out says this, and so does a sign-out in the site's own window.
    ///
    /// Without it the page kept playing as the account just left, and the file brought it back at the
    /// next start (owner 2026-11-19: signed out in the companion, still signed in in the cab).
    pub fn sign_out(&self) -> windows::core::Result<()> {
        let _ = std::fs::remove_file(self.user_data.join(SESSION_FILE));
        *self.restore_cookie.borrow_mut() = None;
        let message = serde_json::json!({ "action": "credential", "cookies": "" }).to_string();
        self.post_script(&message)?;
        // Its profile's own cookies go with it, now, while its page is the one holding them: clearing
        // them later (as the sign-in window opened) was too late — this page put them back the moment
        // they were taken, and the next sign-in found the account still signed in, with no page to pick
        // another one (owner 2026-11-19). Done here, the page has nothing left to restore.
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_2;
        use windows::core::Interface;
        // SAFETY: the WebView is alive while `self` is; the manager is its own.
        if let Some(manager) = self
            .view
            .core()
            .cast::<ICoreWebView2_2>()
            .ok()
            .and_then(|two| unsafe { two.CookieManager().ok() })
        {
            for url in [
                "https://y.qq.com/",
                "https://c.y.qq.com/",
                "https://u.y.qq.com/",
                "https://ptlogin2.qq.com/",
                "https://graph.qq.com/",
            ] {
                // SAFETY: the manager and both strings are ours, alive through the call.
                // `DeleteCookies(name, uri)`: an empty name takes every cookie of that address.
                let _ = unsafe { manager.DeleteCookies(&windows::core::HSTRING::from(""), &windows::core::HSTRING::from(url)) };
            }
        }
        Ok(())
    }

    /// Drops the kept session without a page to tell: signed out while QQ Music's own player wasn't
    /// running, its file would bring the account back at the next start.
    ///
    /// The profile's own cookies go too (`forget_profile_cookies`): the file is what WestPlay keeps, but
    /// the browser holds the account itself, and the next page found it still signed in.
    pub fn forget_session(user_data: &Path) -> std::io::Result<()> {
        std::fs::remove_file(user_data.join(SESSION_FILE))
    }

    /// Drops the profile's own cookie store, with no page to clear them through: the browser keeps
    /// the account in a file of its profile (`EBWebView/Default/Network/Cookies`), so signing out
    /// with the player closed left it signed in at the next start (owner 2026-11-28: the account
    /// came back after a sign-out). Both layouts are tried, `Network`'s first.
    pub fn forget_profile_cookies(user_data: &Path) -> std::io::Result<()> {
        let mut gone = Ok(());
        for folder in ["EBWebView/Default/Network", "EBWebView/Default"] {
            for name in ["Cookies", "Cookies-journal"] {
                let path = user_data.join(folder).join(name);
                match std::fs::remove_file(&path) {
                    Ok(()) => crate::log!("[qq music] its profile's cookies dropped: {}", path.display()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => gone = Err(error),
                }
            }
        }
        gone
    }

    /// Keeps `cookies` for the next start without a page to hand them to: the companion's sign-in
    /// window took them while QQ Music's own player wasn't running, and `start` reads the file back as
    /// it opens (`restore_cookie`). Without it that sign-in was lost, and the app went on with no
    /// credential (owner 2026-11-19, a player's log: `cred: NONE`, `result 104003`).
    pub fn remember_session(user_data: &Path, cookies: &str) {
        write_session(user_data, cookies);
    }

    /// Whether a session is on disk: the account this player would open with. The file is written
    /// when the account signs in and deleted when it signs out (`forget`), so its presence is the
    /// answer for a player that isn't running at all (owner 2026-11-28: the accounts page said
    /// "未登录" for an account signed in all along, simply because QQ Music hadn't been opened yet
    /// this run and only its own page could tell).
    pub fn recalls_session(user_data: &Path) -> bool {
        read_session(user_data).is_some()
    }

    /// Stage a persisted cookie to be handed to the hidden page once it reports ready (a message sent
    /// before the startup script binds its listener would otherwise be dropped).
    pub fn restore_session(&self, cookies: String) {
        *self.restore_cookie.borrow_mut() = Some(cookies);
    }

    /// Whether its page says the account is signed in (`None`: it hasn't said yet this run).
    /// The companion's accounts page asks this, rather than remembering last run's answer.
    pub fn signed_in(&self) -> Option<bool> {
        self.signed_in.get()
    }

    /// What the page said since the last call.
    pub fn take_reports(&self) -> Vec<Report> {
        let mut reports = std::mem::take(&mut *self.pending.borrow_mut());
        for report in &reports {
            if let Report::State(state) = report {
                self.signed_in.set(Some(state.signed_in));
            }
        }
        for message in self.view.take_page_messages() {
            match read_message(&message) {
                Some(Message::Ready) => {
                    // Re-inject the persisted session now the listener is bound, and report signed in.
                    // Taken out first, its borrow ended before anything else is touched: holding it
                    // through `apply_cookies` would be a second mutable borrow of `restore_cookie`
                    // (and `pending`'s own would be a third) — which panicked, taking the host with it
                    // the moment a kept session was restored.
                    let pending_cookie = self.restore_cookie.borrow_mut().take();
                    crate::log!(
                        "[qq music] ready: kept session {}",
                        pending_cookie.as_deref().map_or("none".to_owned(), |c| format!("{} chars", c.len()))
                    );
                    if let Some(cookie) = pending_cookie {
                        let _ = self.apply_cookies(&cookie);
                        self.pending.borrow_mut().push(Report::State(State {
                            signed_in: true,
                            playing: false,
                            avatar: None,
                        }));
                    }
                    // The volume kept last run, before anything plays: the page starts at full
                    // loudness otherwise (its own storage can't keep it: VOLUME_FILE).
                    if let Some(share) = read_volume(&self.user_data) {
                        let _ = self.post_script(
                            &serde_json::json!({ "action": "volume", "percent": share * 100.0 })
                                .to_string(),
                        );
                    }
                    // The cab as it is (the truck's speakers, the head, the camera, the tone): a page
                    // that loaded anew is told it again, before anything plays.
                    for told in self.told.borrow().messages.iter().flatten() {
                        let _ = self.post_script(told);
                    }
                    // The questions asked again now the session is in place: a page loading anew
                    // asks for the account's own lists, and the credential has to be there before
                    // it does (a list asked for without it comes back as everyone's, and the app
                    // keeps it — `homeCache` in qq_music.js).
                    for sent in self.unanswered.borrow().all() {
                        let _ = self.post_script(&sent);
                    }
                }
                Some(Message::Probe(text)) => crate::log!("[qq music] {text}"),
                Some(Message::State(state)) => reports.push(Report::State(state)),
                Some(Message::Answer(answer)) => {
                    self.unanswered.borrow_mut().answered(answer.answer);
                    reports.push(Report::Answer(answer));
                }
                Some(Message::Playback(playback)) => {
                    // The player's own volume, kept as it changes for the next start — only when it
                    // changed (a fade's steps and the page's own reports would write the file many
                    // times a second), and only a volume the player chose (`chosen`), never a fade's.
                    if let Some(share) = playback.as_ref().and_then(|playback| playback.chosen)
                        && self.last_volume.borrow().is_none_or(|kept| (kept - share).abs() > 0.001)
                    {
                        write_volume(&self.user_data, share);
                        *self.last_volume.borrow_mut() = Some(share);
                    }
                    reports.push(Report::Playback(playback));
                }
                None => {}
            }
        }
        reports
    }

    /// Whether the WebView failed since the last call (it's then closed and started again when needed).
    pub fn failed(&self) -> bool {
        self.view.take_failure().is_some()
    }

    /// Takes the WebView off the frame; it closes as it's dropped.
    pub fn close(self, stage: &Stage) {
        let _ = stage.remove(&self.view);
    }
}

/// A message of QQ Music's page (`qq_music.js`).
#[derive(Debug, PartialEq)]
enum Message {
    /// A line for the log.
    Probe(String),
    /// The page is ready (loaded anew).
    Ready,
    State(State),
    Answer(Box<Answer>),
    Playback(Option<Box<Playback>>),
}

fn read_message(message: &str) -> Option<Message> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if let Some(probe) = value.get("qqProbe").and_then(serde_json::Value::as_str) {
        return Some(Message::Probe(probe.to_owned()));
    }
    if value.get("ready").and_then(serde_json::Value::as_bool) == Some(true) {
        return Some(Message::Ready);
    }
    if value.get("answer").is_some() {
        return match serde_json::from_value::<Answer>(value.clone()) {
            Ok(mut answer) => {
                answer.lyrics = answer.lyrics.map(crate::lyrics::Lyrics::checked);
                Some(Message::Answer(Box::new(answer)))
            }
            // An answer that doesn't read: failed, so the app isn't left waiting — and why it didn't,
            // with the start of what the page sent, so a blank page in the cab says something here.
            Err(error) => {
                let id = value.get("answer").and_then(serde_json::Value::as_u64)?;
                let raw: String = message.chars().take(600).collect();
                crate::log!("[qq music] answer {id} didn't read ({error}): {raw}");
                Some(Message::Answer(Box::new(Answer {
                    answer: u32::try_from(id).ok()?,
                    failed: true,
                    ..Default::default()
                })))
            }
        };
    }
    if let Some(playback) = value.get("playback") {
        if playback.is_null() {
            return Some(Message::Playback(None));
        }
        return serde_json::from_value::<Playback>(playback.clone())
            .ok()
            .map(|p| Message::Playback(Some(Box::new(p))));
    }
    serde_json::from_value::<State>(value).ok().map(Message::State)
}

pub fn state_message(state: Option<&State>) -> String {
    serde_json::json!({
        "type": "qqMusic",
        "signedIn": state.map(|s| s.signed_in),
        "playing": state.map(|s| s.playing),
        "avatar": state.and_then(|s| s.avatar.as_deref()),
    })
    .to_string()
}

/// `{"type":"qqMusic","signedIn":false,…}`: the account went, its page's player not running any more to
/// say so (the sign-out button's own answer, so the cab shows signed out at once).
pub fn signed_out_message() -> String {
    serde_json::json!({ "type": "qqMusic", "signedIn": false, "playing": false, "avatar": null }).to_string()
}

/// `{"type":"qqMusicAnswer","id":…,"home":{…}}`: QQ Music's answer to the app's question.
pub fn answer_message(answer: &Answer) -> String {
    let mut message = serde_json::to_value(answer).unwrap_or_default();
    message["type"] = "qqMusicAnswer".into();
    message.to_string()
}

/// `{"type":"qqMusicPlayback","playback":{…}}` (`null`: nothing plays).
pub fn playback_message(playback: Option<&Playback>) -> String {
    serde_json::json!({ "type": "qqMusicPlayback", "playback": playback }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_cabin_pages_commands() {
        let ask: Command =
            serde_json::from_str(r#"{"action":"ask","id":3,"question":{"ask":"search","query":"晴天"}}"#).unwrap();
        assert_eq!(
            ask,
            Command::Ask {
                id: 3,
                question: Question::Search { query: "晴天".into() }
            }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"ask","id":4,"question":{"ask":"home"}}"#).unwrap(),
            Command::Ask { id: 4, question: Question::Home }
        );
        let play: Command = serde_json::from_str(r#"{"action":"play","id":"8584177317","index":2}"#).unwrap();
        assert_eq!(
            play,
            Command::Play {
                id: Some("8584177317".into()),
                songs: None,
                index: Some(2),
                shuffle: None,
                kind: None
            }
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"action":"play"}"#).unwrap(),
            Command::Play { id: None, songs: None, index: None, shuffle: None, kind: None }
        );
        assert!(serde_json::from_str::<Command>(r#"{"action":"start"}"#).unwrap() == Command::Start);
        assert!(serde_json::from_str::<Command>(r#"{"action":"explode"}"#).is_err());
    }

    #[test]
    fn passes_the_page_its_commands_as_the_app_sent_them() {
        let ask = Command::Ask { id: 9, question: Question::Search { query: "周杰伦".into() } };
        assert_eq!(
            serde_json::to_string(&ask).unwrap(),
            r#"{"action":"ask","id":9,"question":{"ask":"search","query":"周杰伦"}}"#
        );
        assert!(ask.for_page() && Command::Next.for_page());
        assert!(!Command::Start.for_page());
    }

    #[test]
    fn keeps_only_safe_ids_for_the_layer() {
        let checked = Question::Lyrics { id: "001fsNdn1zuZnA\"><script>".into() }.checked();
        let Question::Lyrics { id } = checked else { panic!() };
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')));
        assert!(!id.contains('<') && !id.contains('>') && !id.contains('"'));
    }
}
