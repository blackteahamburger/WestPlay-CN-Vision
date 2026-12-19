//! WestPlay host: renders the in-cabin UI in an offscreen WebView2 and feeds it to the game plugin.
//!
//! [`run`] owns one STA thread: it pumps window messages for WebView2, keeps the capture pipeline on the
//! game's GPU, forwards telemetry from the bridge to the page, and beats the host heartbeat.

#[macro_use]
pub mod log;
mod apple_music;
mod bilibili;
pub mod browser;
mod brightness;
mod camera;
mod capture;
mod cursor;
pub mod customize;
pub mod fitted;
mod game_settings;
mod gpu;
pub mod graphics;
mod handover;
mod lan;
mod lyrics;
mod map_process;
pub mod maps;
mod music_folder;
mod netease_music;
pub mod netease_layer;
mod performance;
mod planner;
mod play_log;
mod player;
mod pointer;
mod radio;
pub mod route;
mod route_change;
mod safari;
mod qq_music;
#[cfg(test)]
mod gpu_contention;
pub mod settings;
mod signin;
mod weblogin;
pub mod speakers;
mod spotify;
mod traffic_lights;
pub mod startup;
mod typing;
mod weather;
mod webapp;
mod webview;
pub mod window_corner;
mod worker;
mod youtube;
mod youtube_music;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use westplay_shared::{BridgeMapping, JobInfo, Keybind, Telemetry, TrailerInfo, TruckInfo};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

use capture::Capture;
use gpu::{Gpu, SharedFrame};
use player::{PartSpeakers, Player, PlayerWatch};
use pointer::Pointer;
use route::{RouteUpdate, RouteWatch};
use settings::SharedSettings;
use weather::{Sky, Weather, WeatherWatch};
use webview::{OffscreenWebView, Stage};
use westplay_mapdata::junctions::Turn;

pub use webview::{Error, wait_for_browsers};
/// Size the cabin page is rendered at: the size of the frames the plugin copies into the screen textures.
pub use westplay_shared::{SCREEN_HEIGHT, SCREEN_WIDTH};

/// Built-in page used when no UI URL is given: shows that frames and telemetry arrive.
pub const TEST_PAGE: &str = include_str!("test_page.html");

#[derive(Clone)]
pub enum Content {
    Url(String),
    Html(String),
    /// A built UI folder, served at `https://westplay.cabin/` through a WebView2 virtual host.
    Folder {
        root: PathBuf,
        page: String,
    },
}

/// The address a page of the UI folder is asked for, cache-busted with that page's own timestamp.
///
/// WebView2's virtual host answers from its disk cache, and none of our headers reach it: after a rebuild the
/// cab kept drawing the *old* page out of that cache while the new one sat on disk beside it (owner 2026-12-01,
/// "the main program turned into the old build again"). A different `?v=` is a different cache entry, so the
/// rebuilt page is read from disk; the page's assets are named by content hash, so only the HTML needs this.
fn page_address(root: &std::path::Path, page: &str) -> String {
    let stamp = std::fs::metadata(root.join(page))
        .and_then(|entry| entry.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_secs())
        .unwrap_or(0);
    format!("https://westplay.cabin/{page}?v={stamp}")
}

#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MobileWebUiStatus {
    #[default]
    Off,
    Running { pairing_url: Option<String> },
    Error { message: String },
}

/// Host health, reported about once per second.
#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub webview_version: String,
    pub mobile_web_ui: MobileWebUiStatus,
    /// The GPU frames are handed to the game on (the game's, once it runs).
    pub adapter: Option<String>,
    /// The GPU the cab is drawn on, and the game's (`None` until the game runs).
    pub cab_adapter: Option<String>,
    pub game_adapter: Option<String>,
    /// The PC's GPUs, for the player to choose the cab's (the high-performance ones first).
    pub adapters: Vec<graphics::Adapter>,
    pub frames_per_second: u64,
    pub dropped_total: u64,
    pub game_connected: bool,
    /// Which game is connected (`None`: none, or a plugin that doesn't say).
    pub game: Option<westplay_setup::game::Kind>,
    pub screen_drawing: bool,
    /// Whether the truck the player is in is one WestPlay shows in, as the plugin last saw (`None`: not known yet,
    /// or no game).
    pub truck_supported: Option<bool>,
    /// The coach the player drives: how many speakers its passengers' set plays through (its body's,
    /// from the save's fitted parts). `None` in a truck, with no game, or before the coach's parts are
    /// read: the companion's Coach speakers is greyed out then (owner 2026-11-13).
    pub coach_speakers: Option<u32>,
    /// Whether Windows keeps WestPlay out of the game, told as the game running as administrator: its route,
    /// guidance or weather can't be read then ([`reads_game`]), and the player is told to start it normally.
    pub game_elevated: bool,
    /// Whether the game's own WestPlay plugin is another build's: it can't be seen at all then (every build's
    /// bridge is a name of its own), and WestPlay puts its own in as soon as the game closes
    /// ([`keep_plugins_up_to_date`]). The companion says so.
    pub plugin_outdated: bool,
    /// Whether WestPlay is open on the truck's screen (otherwise the truck's original screen shows, with
    /// WestPlay's button to come back), as the cabin page last said; `None` until it has.
    pub westplay_open: Option<bool>,
    /// Whether YouTube is signed in, as its page last said (`None`: not known, YouTube not run yet), and
    /// whether Google's sign-in window is open. Nothing else of the account.
    pub youtube_signed_in: Option<bool>,
    pub youtube_signing_in: bool,
    /// The same of Spotify: signed in or not (`None`: not known, Spotify not run yet), its sign-in window open.
    pub spotify_signed_in: Option<bool>,
    pub spotify_signing_in: bool,
    /// The same of Apple Music: signed in or not (`None`: not known, Apple Music not run yet), Apple's sign-in
    /// window open.
    pub apple_music_signed_in: Option<bool>,
    pub apple_music_signing_in: bool,
    /// Whether the sites the apps show are signed in (Bilibili, NetEase Cloud Music, QQ Music), and whether
    /// each one's window is open (weblogin.rs).
    pub web_logins: weblogin::Logins,
    /// Whether KuGou Music is signed in, as its layer says (`/kugou/health`; `None`: its layer isn't there).
    pub kugou_signed_in: Option<bool>,
    /// Whether the desktop QR sign-in window is open.
    pub kugou_signing_in: bool,
    /// Whether Kuwo Music is signed in, as the same layer says (`/kuwo/health`; `None`: its layer isn't
    /// there), and whether its sign-in page is open in a window on the desktop.
    pub kuwo_signed_in: Option<bool>,
    pub kuwo_signing_in: bool,
    /// The map of the profile played: ready, being built, waiting for the game to close...
    pub map: maps::MapStatus,
    /// The map the cab shows: its folder in WestPlay's maps, and when it was built (the companion's
    /// onboarding shows it too).
    pub map_folder: Option<String>,
    pub map_built: Option<u64>,
    /// Every profile's map: ready, being built, to build, failed...
    pub profile_maps: Vec<maps::ProfileMap>,
    pub error: Option<String>,
}

/// The companion window's requests to sign YouTube, Spotify or Apple Music in or out (or to know whether it
/// is), from any thread, for the host to carry out as the cab's apps would.
#[derive(Debug, Default)]
pub struct AccountRequests {
    pub youtube: AccountRequest,
    pub spotify: AccountRequest,
    pub apple_music: AccountRequest,
    /// The apps' own sites: Bilibili, NetEase Cloud Music, QQ Music (weblogin.rs).
    pub bilibili: AccountRequest,
    pub netease: AccountRequest,
    pub qq_music: AccountRequest,
    /// KuGou Music's account. The layer serves the desktop QR and signs the user out.
    pub kugou: AccountRequest,
    /// Kuwo Music's, as KuGou's: its layer's account (`/kuwo/health`), signed in on the page that layer
    /// serves (`/kuwo/login`), signed out on its own route (`netease_layer::kuwo_sign_out`).
    pub kuwo: AccountRequest,
}

/// One service's request, the latest not carried out yet.
#[derive(Debug, Default)]
pub struct AccountRequest(AtomicU8);

/// What the companion asks of a service's sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountAction {
    SignIn,
    SignOut,
    /// Run it (hidden), so whether it's signed in is known (the onboarding's sign-in steps, shown).
    Check,
}

impl AccountRequest {
    const NONE: u8 = 0;
    const SIGN_IN: u8 = 1;
    const SIGN_OUT: u8 = 2;
    const CHECK: u8 = 3;

    /// Asks for it (replacing a request not carried out yet).
    pub fn request(&self, action: AccountAction) {
        let value = match action {
            AccountAction::SignIn => Self::SIGN_IN,
            AccountAction::SignOut => Self::SIGN_OUT,
            AccountAction::Check => Self::CHECK,
        };
        self.0.store(value, Ordering::Release);
    }

    /// The latest request not carried out yet, if any.
    pub fn take(&self) -> Option<AccountAction> {
        match self.0.swap(Self::NONE, Ordering::AcqRel) {
            Self::SIGN_IN => Some(AccountAction::SignIn),
            Self::SIGN_OUT => Some(AccountAction::SignOut),
            Self::CHECK => Some(AccountAction::Check),
            _ => None,
        }
    }
}

/// A request to open or close WestPlay on the truck's screen (the companion window's switch), from any
/// thread, for the host to pass on to the cabin page, which owns that state (its sidebar's truck button and
/// its WestPlay button change it too).
#[derive(Debug, Default)]
pub struct OpenRequest(AtomicU8);

impl OpenRequest {
    const NONE: u8 = 0;
    const CLOSE: u8 = 1;
    const OPEN: u8 = 2;

    /// Asks for WestPlay to be opened or closed (replacing a request not passed on yet).
    pub fn request(&self, open: bool) {
        self.0.store(if open { Self::OPEN } else { Self::CLOSE }, Ordering::Release);
    }

    /// The latest request not passed on yet, if any.
    pub fn take(&self) -> Option<bool> {
        match self.0.swap(Self::NONE, Ordering::AcqRel) {
            Self::OPEN => Some(true),
            Self::CLOSE => Some(false),
            _ => None,
        }
    }
}

pub struct Config {
    pub width: u32,
    pub height: u32,
    pub content: Content,
    /// WebView2 user data (cache, cookies) lives here.
    pub data_dir: PathBuf,
    /// Requests to open or close WestPlay on the truck's screen, from any thread.
    pub open_request: Arc<OpenRequest>,
    /// Signing YouTube or Spotify in or out (or finding out whether it is), from the companion window.
    pub accounts: Arc<AccountRequests>,
    /// Called on the host thread about once per second, and right after WestPlay opens or closes.
    pub on_status: Box<dyn FnMut(&Status) + Send>,
    /// The player's settings; changes are applied as they happen.
    pub settings: Arc<SharedSettings>,
    /// Called when the cabin page changes a setting itself (its Settings' wallpaper), after it's applied: to
    /// keep it and tell the companion.
    pub on_settings: Box<dyn FnMut(&settings::Settings) + Send>,
    /// Bumped whenever the player's wallpapers or icon sets change (`customize`): the page is told again.
    pub customize_changed: Arc<std::sync::atomic::AtomicU64>,
    /// The game WestPlay is set up in (the companion's setup sets it): its map is built for the cab.
    pub game: Arc<maps::SetUpGame>,
    /// WestPlay's map builder (`westplay-maps.exe`), each map built in a process of its own; `None`: built in
    /// WestPlay's (a development build that hasn't built it).
    pub map_builder: Option<PathBuf>,
}

struct Pipeline {
    gpu: Gpu,
    /// Holds the shared frame texture (and its name) alive.
    capture: Capture,
}

/// Whether the game's plugins are being looked at now: one pass at a time (a pass reads a few hundred kilobytes,
/// and the passes are spawned from the loop as well as from the start).
static PLUGINS_LOOKED_AT: AtomicBool = AtomicBool::new(false);

/// The last thing said about a game's plugin: a game left running with another build's one can't be put right
/// until it closes, and the passes every half minute mustn't say the same thing again each time.
static PLUGIN_SAID: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Whether a game found was left with another build's plugin (the companion says so: the game can't be seen at
/// all until this WestPlay's is in, and that has to wait for the game to close).
static PLUGIN_OUTDATED: AtomicBool = AtomicBool::new(false);

/// Says `message` in the log, once while it stays the same line.
fn said_plugin(message: String) {
    let mut said = PLUGIN_SAID.lock().unwrap_or_else(|poison| poison.into_inner());
    if *said == message {
        return;
    }
    log!("{message}");
    *said = message;
}

/// The game's own copy of WestPlay's plugin, put back to this build's (`westplay.dll`, the one shipped beside
/// this exe). A game left with another build's plugin can't talk to this WestPlay at all — every build's bridge
/// is a name of its own (`westplay_shared::BRIDGE_VERSION`) — so the game says nothing of itself and the
/// companion shows it as not running (a player's other machine, 2026-11-01: the plugin there logged 24 telemetry
/// channels where this build has 33, and 2.1.4's bridge is `v26`; the plugin in that game wasn't this one).
///
/// A plugin can't be replaced while the game has it open, so this runs at the start, again as the game closes
/// (the first moment the file is free), and every half minute while no game is seen at all: a game left with the
/// old one is put right without the player having to reinstall anything.
fn keep_plugins_up_to_date() {
    use westplay_setup::game;
    use westplay_setup::plugin::{self, State};
    if PLUGINS_LOOKED_AT.swap(true, Ordering::AcqRel) {
        return;
    }
    let ours = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(plugin::FILE_NAME)));
    let mut outdated = false;
    for found in westplay_setup::game::Kind::ALL.into_iter().flat_map(game::find) {
        let Some(ours) = ours.as_deref().filter(|ours| ours.is_file()) else { break };
        match plugin::state(&found, ours) {
            Ok(State::Current) => {}
            Ok(state) => {
                let said = if matches!(state, State::Missing) { "missing" } else { "another build's" };
                match plugin::install(&found, ours) {
                    Ok(_) => said_plugin(format!(
                        "the game's WestPlay plugin was {said}: this build's put in {} (the game starts it next time it runs)",
                        found.dir.display()
                    )),
                    Err(error) => {
                        outdated = true;
                        said_plugin(format!(
                            "the game's WestPlay plugin is {said} and can't be replaced now ({error}): that's why the game says nothing of itself — close the game and start WestPlay again"
                        ));
                    }
                }
            }
            Err(error) => said_plugin(format!("couldn't read the game's WestPlay plugin: {error}")),
        }
    }
    PLUGIN_OUTDATED.store(outdated, Ordering::Release);
    PLUGINS_LOOKED_AT.store(false, Ordering::Release);
}

/// Runs until `stop` is set. Blocks the calling thread, which becomes the WebView2 UI thread.
pub fn run(mut config: Config, stop: Arc<AtomicBool>) -> Result<(), Error> {
    startup::mark("host: started");
    // SAFETY: COM on this thread, once, before anything on it uses COM (WebView2 needs a single-threaded
    // apartment).
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let bridge = Arc::new(BridgeMapping::open()?);
    let host = &bridge.bridge().host;
    host.pid.store(std::process::id(), Ordering::Release);
    startup::mark("host: game bridge open");
    // The game's own plugin, put right where it isn't this build's (in the background: it reads files and, only
    // where it must, writes one).
    std::thread::spawn(keep_plugins_up_to_date);

    let stage = Stage::new(westplay_shared::SCREEN_WIDTH, westplay_shared::FRAME_HEIGHT)?;
    // The GPU the cab is drawn on (graphics.rs): the player's choice, and nothing else — WestPlay never
    // picks one by itself, so it never draws on the game's card and fights it for it. Every WebView of
    // this run draws on it.
    let mut adapters = graphics::adapters();
    let mut chosen_gpu = config.settings.get().graphics.gpu;
    let cab_gpu = graphics::choose(chosen_gpu.as_deref(), &adapters);
    webview::draw_on(cab_gpu.map(graphics::browser_argument));
    if let Some(luid) = cab_gpu {
        log!("the cab is drawn on {}", graphics::name_of(luid, &adapters).unwrap_or_default());
    }
    let webview = cab_webview(&stage, config.width, config.height, &config.data_dir.join("webview2"))?;
    // Paced at the Screen Refresh Rate's, like the companion's pages: the rate the host hands the game frames at is
    // the rate the map draws at now (maps/frameCap.ts), so a hand-over finds the frame it just drew, and the page
    // costs the GPU no more than the game's own share can spare it. (Its own rate was kept from 2026-12-08 to
    // 2026-12-09, when the map drew faster than the hand-over: at 165 a second it took 6% of a graphics card the game
    // was already holding 89% of, and the map fell to 28 frames a second in towns — owner 2026-12-09, the zoom
    // stepping with Wallpaper Engine closed.)
    stage.add(&webview, true)?;
    startup::mark("host: cabin browser (WebView2) ready");
    // The player's own folders are mapped before the page is asked for. Asked for afterwards, the page can load
    // first, ask for its wallpaper's or its map's file, be told this host has nothing, and keep those images
    // broken until it reloads: the cab's wallpaper black, the Maps app with nothing to draw. (WebView2 only
    // takes a virtual host mapping for pages that haven't been to that host yet.)
    let maps_dir = config.data_dir.join("maps");
    let _ = std::fs::create_dir_all(&maps_dir);
    webview.map_folder_to_any_page("westplay.maps", &maps_dir)?;
    // The player's own wallpapers and icon sets (customize.rs), listed off this thread: deciding whether an
    // image is dark or light decodes it, which mustn't hold the screen up.
    let customize_dir = config.data_dir.join(customize::FOLDER);
    let _ = std::fs::create_dir_all(&customize_dir);
    webview.map_folder_to_any_page("westplay.customize", &customize_dir)?;
    // Player: the game's music folder, listed off this thread (music_folder.rs); its songs' covers for the page.
    let music_covers = config.data_dir.join("music-covers");
    let _ = std::fs::create_dir_all(&music_covers);
    webview.map_folder_to_any_page(music_folder::COVERS_HOST, &music_covers)?;
    // Safari: its tabs' pictures for its tab overview (safari.rs).
    let safari_pictures = config.data_dir.join("safari-tabs");
    let _ = std::fs::create_dir_all(&safari_pictures);
    webview.map_folder_to_any_page(safari::TABS_HOST, &safari_pictures)?;
    // WestPlay's page on the truck's instrument cluster (Settings › Display & Performance › Instrument Cluster):
    // its own page on the frame's bottom half, in the cabin's own WebView2 profile, so the cabin page tells it
    // what to draw through the page's own localStorage (`westplay-cluster`). Its page is the installed cabin
    // folder's beside `cabin.html`: a dev host's URL or HTML has none.
    let mut cluster_view: Option<OffscreenWebView> = None;
    let mut cluster_visible = false;
    let mut welcome = NativeWelcome::default();
    let mut waiting_for_welcome = false;
    match &config.content {
        Content::Url(url) => webview.navigate(url)?,
        Content::Html(html) => webview.navigate_to_string(html)?,
        Content::Folder { root, page } => {
            webview.map_folder("westplay.cabin", root)?;
            webview.navigate(&page_address(root, page))?;
        }
    }
    startup::mark("host: cabin page requested");
    // What WestPlay costs while the game runs, in the log each minute (performance.rs).
    let mut meter = performance::Meter::new(match &config.content {
        Content::Url(url) => performance::host_of(url).unwrap_or_default(),
        Content::Html(_) => String::new(),
        Content::Folder { .. } => "westplay.cabin".to_string(),
    });
    // The player's maps and wallpapers are mapped above, before the page: only the music folder's listing is
    // left to start here.
    let music_watch = music_folder::FolderWatch::start(music_covers);
    // The folder and its songs as last listed (sent again when the page reloads).
    let mut music_dir: Option<PathBuf> = None;
    let mut music_listing: Option<String> = None;
    let (customize_list, customize_listed) = std::sync::mpsc::channel::<String>();
    let mut customize_posted: Option<u64> = None;
    let mut customize_message: Option<String> = None;
    let map_watch = maps::MapWatch::start(
        maps_dir.clone(),
        config.game.clone(),
        config.settings.clone(),
        config.map_builder.clone(),
    );
    let mut map_shown: (Option<String>, Option<u64>) = (None, None);
    let mut status = Status {
        webview_version: webview.version.clone(),
        cab_adapter: cab_gpu.and_then(|luid| graphics::name_of(luid, &adapters)),
        adapters: adapters.clone(),
        ..Default::default()
    };
    // The sites' sign-ins, on the profiles the apps' pages use (weblogin.rs).
    let web_logins = weblogin::WebLogins::new(&config.data_dir);

    let mut pipeline: Option<Pipeline> = None;
    let mut generation_counter = 0u32;
    let mut last_check = Instant::now() - Duration::from_secs(10);
    let mut last_stats = Instant::now();
    let mut last_telemetry_post = Instant::now();
    // TruckersMP's players around the player (the plugin's, from TruckersMP's SDK), as last sent: the game
    // frame they're from, and when that was last sent.
    let mut nearby_sent: Option<u64> = None;
    let mut last_nearby_post = Instant::now();
    let mut last_telemetry: Option<Telemetry> = None;
    // Whether the game's fatigue simulation is on, as last told the page (sent again to a reloaded page).
    let mut fatigue_sent: Option<bool> = None;
    // The traffic lights ahead, read from the game's own memory (traffic_lights.rs): the SDK has no
    // channel for them. The cabin's guidance shows the next one's state and countdown.
    let traffic_lights = traffic_lights::TrafficLights::new();
    let mut last_traffic_light: Option<traffic_lights::Light> = None;
    let mut last_truck: Option<TruckInfo> = None;
    let mut last_vehicle = None;
    let mut receivers = westplay_setup::profiles::GpsReceivers::default();
    let mut bundled = Vec::new();
    let mut receiver_game = None;
    let mut registered_truck = None;
    let mut receiver_message = None;
    let mut last_job: Option<JobInfo> = None;
    // The passenger job's leg (the SDK's `bus_job`): the cab's timetable app shows where the coach is in its
    // itinerary, and only while there is one. Sent again to a reloaded page.
    let mut last_coach: Option<westplay_shared::CoachJob> = None;
    // The same leg's stops and due time, from the player's save (the SDK's `bus_job` has neither): sent with
    // the coach, and again when a newer save changes them.
    let mut bus_schedule: Option<westplay_mapdata::save::BusSchedule> = None;
    let mut last_bus: Option<westplay_mapdata::save::BusSchedule> = None;
    // Those stops' names in the game's language, read with the schedule.
    let mut stop_names: Option<std::sync::Arc<westplay_mapdata::stops::StopNames>> = None;
    let mut last_trailer: Option<TrailerInfo> = None;
    let mut last_layout: Option<u32> = None;
    // The game's menu gone while it's still paused (`camera::MenuGone`), and as last told to the page.
    let mut menu = camera::MenuGone::default();
    let mut menu_gone = false;
    // Whether the camera was outside the cab, as last said in the log.
    let mut was_outside = false;
    // The players' tone (the cab's Settings › Equalizer), passed on with the cab ([`settings::SoundSettings`]).
    let mut equalizer = config.settings.get().sound.playing();
    // And whether the sound comes from the truck's own speakers, each heard from where it sits in the cab (the
    // cab's Settings › Sound): off, the players are told no speakers at all (FIXES §72).
    let mut spatial = config.settings.get().sound.spatial;
    // The music's spectrum wanted by the cab (its Equalizer open): asked of the players with the cab.
    let mut spectrum = false;
    // The cab as last told to the cab's own page (NetEase Cloud Music's app places its sound the same way the
    // music pages do): speakers, head, camera and tone, sent again only as one changes.
    let mut cab_told: Option<(Option<Vec<speakers::Speaker>>, speakers::Head, bool, f32, speakers::Equalizer)> =
        None;
    // The screen's light (`brightness.rs`), as the page's Settings set it: full till it says.
    let mut screen_light = 1.0;
    // Where the page is on the frame (`westplay_shared::page_place`): the whole frame until a screen asks for another
    // shape, or a bus's Gps part for its glass.
    let mut page_place = westplay_shared::PagePlace {
        left: 0,
        top: 0,
        width: config.width,
        columns: config.width,
        rows: config.height,
        height: config.height,
    };
    let mut pointer = Pointer::new(config.width, config.height);
    let mut mobile_enabled = false;
    let mut lan: Option<lan::Lan> = None;
    let mut tap = None;
    let mut remote_pointer: Option<Pointer> = None;
    let mut remote_session = 0;
    let mut remote_place = page_place;
    // The screen's cursor, drawn into the frames the game takes (cursor.rs), and whether the page was last told the
    // host draws it (`None`: not told since it loaded).
    let mut cursor = cursor::Cursor::new(Instant::now());
    let mut cursor_told = None;
    // Whether what's under the cursor is light, as last read from the frame (`capture::Capture::light_under`).
    let mut cursor_light: Option<bool> = None;
    // What the player's latest save says (their garages, a map WestPlay doesn't allow), kept to send again
    // when the page reloads.
    let player_watch = PlayerWatch::start(bridge.clone());
    // The speakers of the parts of the truck the player is in, for the trucks whose speakers come with them.
    let mut part_speakers: Option<PartSpeakers> = None;
    // The coach the player is in: its driver's and its passengers' speakers, by its body as the game tells it the
    // moment the player gets in (`speakers::coach`: its model and axles; never the save).
    let mut coach_sets: Option<(Vec<speakers::Speaker>, Vec<speakers::Speaker>)> = None;
    let mut player_messages: Vec<String> = Vec::new();
    // The game's GPS route, and the truck's progress along it, kept to send again when the page reloads.
    let route_watch = RouteWatch::start(bridge.clone(), map_watch.played.clone(), maps_dir.clone());
    // The host's number for the route shown (`route::RouteUpdate::Route`).
    let mut route_number: Option<u32> = None;
    let (mut route_message, mut route_paths_message, mut route_next_message): (
        Option<String>,
        Option<String>,
        Option<String>,
    ) = (None, None, None);
    // The game's weather, kept to send again when the page reloads.
    let weather_watch = WeatherWatch::start(bridge.clone());
    let mut weather_message: Option<String> = None;
    // Whether the game's window shows (as last told the page; sent again to a reloaded page).
    let mut game_shown = true;
    // Whether the game runs (its process, the plugin's pid), as last told the page. As it closes (or crashes)
    // the web players close with it, so none plays on, unseen, with the game gone (2026-10-21).
    let mut game_running = false;
    // Whether Windows keeps WestPlay out of the game (`reads_game`), looked at once for each game (its pid).
    let (mut elevated_pid, mut game_elevated) = (0, false);
    // When the game's own plugin was last looked at (`keep_plugins_up_to_date`): at once while no game is seen.
    let mut plugin_checked: Option<Instant> = None;
    // Whether the game runs under TruckersMP (its client's module loaded in it), as last told the page, and
    // when that was last looked for (every few seconds while the game runs and it isn't found).
    let mut truckersmp = false;
    let mut truckersmp_checked = Instant::now() - TRUCKERSMP_CHECK_EVERY;
    // The game it runs in, as last told the page with it (its servers are that game's).
    let mut truckersmp_game: Option<westplay_setup::game::Kind> = None;
    // The page's changes to the game's route, waiting for the plugin's answer.
    let mut route_changes = route_change::RouteChanges::default();
    // WestPlay's own routes to a place, planned for the page before Go (planner.rs), and the one picked
    // being handed to the game's GPS (handover.rs).
    let mut planner = planner::Planner::start();
    let mut following: Option<Following> = None;
    // The game's route as its map nodes (0 for points inside junctions), for the hand-over.
    let mut route_uids: Option<Vec<u64>> = None;
    // The game's waypoints with the route, the ones WestPlay put in to hold a route it handed over (kept once
    // it follows: they stay in the game's route), and the player's stops among them as last told to the page.
    let mut route_waypoints: Vec<u64> = Vec::new();
    let mut held_vias: Vec<u64> = Vec::new();
    let mut route_stops_message: Option<String> = None;
    // Whether the player's keyboard types into the page's field, as last told to the page.
    let mut typing_state: Option<westplay_shared::TypingState> = None;
    // YouTube's player, while the page uses it, and how it last played (sent again when the page reloads).
    let mut youtube: Option<youtube::YouTube> = None;
    // Bilibili's player, the same shape: its own hidden page (bilibili.com), its own WebView2
    // profile (its cookies are Bilibili's, apart from YouTube's), its own reports and answers,
    // drawn by the YouTube app's own page.
    let mut bilibili: Option<bilibili::Bilibili> = None;
    let mut bilibili_message: Option<String> = None;
    let mut bilibili_account_message: Option<String> = None;
    let mut bilibili_was_playing = false;
    let mut bilibili_log = play_log::PlayLog::new("bilibili");
    let mut bilibili_stuck = play_log::Stuck::default();
    // Whether the game's camera is outside the cab (YouTube's sound muffled then), and the player's camera
    // settings in the game (it turns with the steering).
    let mut camera = camera::Camera::default();
    let mut game_settings = game_settings::GameSettings::new();
    let mut youtube_message: Option<String> = None;
    // Whether YouTube's page is signed in (and the picture for it), as last told: sent again to a reloaded
    // page. Only in memory, never kept.
    let mut youtube_account_message: Option<String> = None;
    // Whether YouTube's video was playing at its last report: a video that stops to buffer is logged.
    let mut youtube_was_playing = false;
    // The picture not over YouTube's page last logged, and its video: logged as it changes, not every report.
    let mut youtube_picture: Option<(Option<String>, String)> = None;
    // Each player's playing, for the log (play_log.rs).
    let mut youtube_log = play_log::PlayLog::new("youtube");
    // A video loading too long: the log says why, as the page reads it.
    let mut youtube_stuck = play_log::Stuck::default();
    let mut spotify_log = play_log::PlayLog::new("spotify");
    let mut apple_music_log = play_log::PlayLog::new("apple music");
    let mut youtube_music_log = play_log::PlayLog::new("youtube music");
    // Spotify's web player, while the page uses it, and what it last said (sent again when the page reloads):
    // signed in or not, and what plays.
    let mut spotify: Option<spotify::Spotify> = None;
    let mut spotify_state: Option<spotify::State> = None;
    let mut spotify_signing_in = false;
    // Each service's sign-in confirming after its window closed signed in (youtube.rs, spotify.rs).
    let (mut youtube_window_open, mut youtube_confirming) = (false, false);
    let (mut bilibili_window_open, mut bilibili_confirming) = (false, false);
    let mut spotify_confirming = false;
    let mut spotify_playback: Option<String> = None;
    // Apple Music's web player, the same way.
    let mut apple_music: Option<apple_music::AppleMusic> = None;
    let mut apple_music_state: Option<apple_music::State> = None;
    let (mut apple_music_window_open, mut apple_music_confirming) = (false, false);
    let mut apple_music_playback: Option<String> = None;
    // YouTube Music's web player, the same way (on the cabin page's profile, sharing YouTube's sign-in).
    let mut youtube_music: Option<youtube_music::YouTubeMusic> = None;
    let mut youtube_music_state: Option<youtube_music::State> = None;
    let (mut youtube_music_window_open, mut youtube_music_confirming) = (false, false);
    let mut youtube_music_playback: Option<String> = None;
    // The web app (a streaming site's own page: Bilibili, QQ Music or NetEase Cloud Music) while the page shows
    // one, how it is (sent again when the page reloads), and the field of its page the player's keyboard types
    // into (its number, 0: none, as the game plugin reads it).
    let mut webapp: Option<webapp::WebApp> = None;
    // QQ Music's own player (ui/src/cabin/apps/qq): its hidden page, and what it last said.
    let mut qq_music: Option<qq_music::QqMusic> = None;
    let mut qq_music_state: Option<String> = None;
    let mut qq_music_playback: Option<String> = None;
    // The app's questions that came before its Start: asked again once the page is up.
    let mut qq_music_early: Vec<qq_music::Command> = Vec::new();
    // Signing out asked for by the app in the cab (not the companion): its page is closed for the sign-out
    // window, and comes back once the window is done — the app sent its Start once and won't again
    // (owner 2026-11-28).
    let mut qq_music_back_after_sign_out = false;
    // KuGou Music's sign-in window (`signin::KUGOU`): its QR, served by its own layer, in a window on the PC's
    // desktop — the phone scans it there, so the cab has no part in it (owner 2026-11-28).
    let mut kugou_sign_in: Option<signin::SignInWindow> = None;
    // Kuwo Music's sign-in window (`signin::KUWO`): the same, its layer's own page (`/kuwo/login`).
    let mut kuwo_sign_in: Option<signin::SignInWindow> = None;
    // The last time that window's cookies were read (`None`: not read since it opened). The loop below runs
    // every millisecond; WebView2 answers a cookie read asynchronously, so it's asked every two seconds.
    let mut kuwo_cookies_at: Option<std::time::Instant> = None;
    // The cookie names that window had last time they were read (the log says so when they change).
    let mut kuwo_cookie_names: Vec<String> = Vec::new();
    // NetEase Cloud Music's layer (`netease_layer`): the app starts it, and the host finds the port it
    // came up on. The page asks this host for it, then talks to the layer itself over the loopback.
    let netease = netease_music::Netease::new();
    if let Some((port, _signed_in, _nickname)) = netease_layer::PORTS
        .iter()
        .copied()
        .find_map(|port| netease_layer::health(port).map(|health| (port, health.0, health.1)))
    {
        netease.started(port);
    }    let mut webapp_message: Option<String> = None;
    let mut webapp_typed = 0u32;
    let mut webapp_selected = 0u32;
    // The cabin's own Chinese input method is reading the player's keys for the page's field: they're kept
    // out of the page itself meanwhile (the page would take the letters the composition is reading).
    let mut ime_takes_keys = false;
    // The song it last said its page plays (its words change line by line: each isn't news for the log).
    let mut webapp_song: Option<String> = None;
    // Player's own player (music_folder.rs), while the page uses it, and what it last said played.
    let mut music_player: Option<music_folder::Player> = None;
    let mut music_player_playback: Option<String> = None;
    let mut music_player_log = play_log::PlayLog::new("player");
    // Live radio's own player (radio.rs), while the page uses it, and what it last said played.
    let mut radio: Option<radio::Radio> = None;
    let mut radio_playback: Option<String> = None;
    let mut radio_log = play_log::PlayLog::new("radio");
    // Safari's pages (safari.rs), while the page uses them, and what each tab last said (sent again when the page
    // reloads) and whether any plays.
    let mut safari: Option<safari::Safari> = None;
    let mut safari_tabs: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    let mut safari_playing = false;
    // The settings generation last applied (`None`: apply them once at startup).
    let mut applied_settings = None;
    // Each keybind's presses and holds the page was told of (`PluginBlock::keybind_presses`, `keybind_holds`).
    let mut keybind_presses =
        bridge.bridge().plugin.keybind_presses.each_ref().map(|count| count.load(Ordering::Acquire));
    let mut keybind_holds = bridge.bridge().plugin.keybind_holds.each_ref().map(|count| count.load(Ordering::Acquire));
    // The cluster's own key's (I) presses the page was told of (`PluginBlock::cluster_toggles`).
    let mut cluster_toggles = bridge.bridge().plugin.cluster_toggles.load(Ordering::Acquire);
    let mut last_frames = 0;
    // The startup stages still to log (`startup`), checked every turn until all are reached. The game's
    // screen frame counter as found: a session before this one may have left it counting.
    let mut startup_pending = true;
    let screen_frame_before = bridge.bridge().plugin.screen_frame.load(Ordering::Relaxed);

    let mut browser_gone = false;
    let mut gpu_changed = false;
    // How many pipelines a stalled page had built anew (each waits longer: see `capture::STALL`).
    let mut stall_rebuilds: u32 = 0;
    let mut game_liveness = Liveness::default();
    while !stop.load(Ordering::Relaxed) {
        pump_messages();
        host.heartbeat.fetch_add(1, Ordering::Release);
        // Set for this turn when the game has just closed: every web player closes, as its WebView failing
        // closes it (below), the page told so.
        let mut players_closing = false;
        // A captured frame that came before its turn goes out now that it's due.
        // The cursor drawn over it where the mouse is now, the page squeezed into the frame as it's laid out.
        if let Some(pipeline) = &pipeline {
            let look = cursor.look_for_page(Instant::now(), page_place.width, page_place.height);
            pipeline.capture.flush(look, page_place.into());
            if let Some(tap) = &tap {
                pipeline.capture.mirror(tap);
            }
            // Dark over something light, light over something dark: as the frame shows what's under it, whatever
            // draws it (owner 2026-11-09: "it shouldn't care what lies under it, app or not").
            if let Some(light) = pipeline.capture.light_under()
                && cursor_light != Some(light)
            {
                cursor_light = Some(light);
                cursor.set_light(light, Instant::now());
            }
        }
        // The page's process failed (a crash, or hung): load it again, and it gets the current state again
        // as it announces itself. The browser's: this WebView is gone, so start over (`BrowserGone`).
        match webview.take_failure() {
            // A frame's process died: only that iframe is blank, the page around it keeps
            // what it holds (a playing song, the app open). Loaded again by name or source;
            // WebView2 naming no frame leaves nothing to do but the page's own reload, which
            // the next arm does only when the page itself failed.
            Some(webview::Failure::Frame) => {
                let frames = webview.take_frames();
                startup::mark(&format!(
                    "host: the cabin page's frame failed; loading {} again",
                    frames.len()
                ));
                if frames.is_empty() {
                    if let Err(e) = webview.reload() {
                        status.error = Some(format!("the cabin page couldn't be reloaded: {e}"));
                        (config.on_status)(&status);
                    }
                } else {
                    let _ = webview.reload_frames(&frames);
                }
            }
            Some(webview::Failure::Page) => {
                startup::mark("host: the cabin page's process failed; reloading it");
                if let Err(e) = webview.reload() {
                    status.error = Some(format!("the cabin page couldn't be reloaded: {e}"));
                    (config.on_status)(&status);
                }
            }
            Some(webview::Failure::Browser) => {
                browser_gone = true;
                break;
            }
            None => {}
        }
        if let Some(view) = &cluster_view
            && let Some(failure) = view.take_failure()
        {
            // The instrument page is optional. Its failure must not leave the truck's display blank.
            let _ = view.take_frames();
            if matches!(failure, webview::Failure::Browser) {
                browser_gone = true;
                break;
            }
            if let Err(error) = view.reload() {
                log!("cluster: unable to reload its page: {error}");
                cluster_visible = false;
                host.cluster_enabled.store(0, Ordering::Release);
                let _ = stage.show_cluster(false);
                let _ = stage.remove_cluster(view);
                cluster_view = None;
            }
        }
        if startup_pending {
            startup_pending = log_startup(&bridge, pipeline.as_ref(), screen_frame_before);
        }

        // Keep the original animation visible. Both pages resume on the same power edge.
        host.screen_enabled.store(u32::from(!waiting_for_welcome), Ordering::Release);
        let cluster = if waiting_for_welcome { westplay_shared::CLUSTER_STARTUP_MASK } else { u32::from(cluster_visible) };
        host.cluster_enabled.store(cluster, Ordering::Release);
        if let Some(open) = config.open_request.take() {
            let _ = webview.post_json(&westplay_message(open));
        }
        // The companion's YouTube, Spotify and Apple Music sign-ins or sign-outs, as the cab's would be (or only
        // running it, to know whether it's signed in).
        if let Some(action) = config.accounts.youtube.take()
            && let Some(player) = start_youtube(&mut youtube, &stage, &config)
        {
            match action {
                AccountAction::SignIn => drop(player.command(&youtube::Command::SignIn)),
                AccountAction::SignOut => {
                    let _ = player.command(&youtube::Command::SignOut);
                    // YouTube Music shares the sign-in: its page again, signed out.
                    if let Some(music) = &youtube_music {
                        let _ = music.reload();
                    }
                }
                AccountAction::Check => {}
            }
        }
        if let Some(action) = config.accounts.spotify.take()
            && let Some(player) = start_spotify(&mut spotify, &stage, &config)
        {
            let _ = player.command(&match action {
                AccountAction::SignIn => spotify::Command::SignIn,
                AccountAction::SignOut => spotify::Command::SignOut,
                AccountAction::Check => spotify::Command::Start,
            });
        }
        if let Some(action) = config.accounts.apple_music.take()
            && let Some(player) = start_apple_music(&mut apple_music, &stage, &config)
        {
            let _ = player.command(&match action {
                AccountAction::SignIn => apple_music::Command::SignIn,
                AccountAction::SignOut => apple_music::Command::SignOut,
                AccountAction::Check => apple_music::Command::Start,
            });
        }
        // KuGou Music's account: its own layer's (`/kugou/health`). Signing in is the QR its layer serves
        // (`/kugou/login`), in a window of WestPlay's on the PC's desktop — the phone scans it there, and the
        // window closes itself once the layer is signed in; signing out is the layer's own route, and asking is
        // what the status already does every pass.
        if let Some(action) = config.accounts.kugou.take() {
            match action {
                AccountAction::SignIn => {
                    if let Some(port) = netease_layer::PORTS
                        .iter()
                        .copied()
                        .find(|&port| netease_layer::health(port).is_some())
                    {
                        let address = format!("http://127.0.0.1:{port}/kugou/login");
                        let opened = crate::webview::environment_for(&config.data_dir.join("webview2-kugou"))
                            .and_then(|environment| signin::SignInWindow::open_at(&environment, &signin::KUGOU, &address));
                        match opened {
                            Ok(window) => {
                                log!("[kugou] sign-in window open at {address}");
                                kugou_sign_in = Some(window);
                            }
                            Err(error) => log!("[kugou] sign-in window didn't open: {error:?}"),
                        }
                    } else {
                        log!("[kugou] sign-in: its layer isn't running");
                    }
                }
                AccountAction::SignOut => {
                    if let Some(port) = netease_layer::PORTS
                        .iter()
                        .copied()
                        .find(|&port| netease_layer::health(port).is_some())
                    {
                        let signed_out = netease_layer::kugou_sign_out(port);
                        log!("[kugou] signed out on its layer: {signed_out}");
                    }
                }
                AccountAction::Check => {}
            }
        }
        // KuGou Music's window: the page says it's signed in once the phone's scan did (the layer's own
        // `/kugou/health` is what the status reads), and it's closed then — or a player closed it, and that's
        // that (the account stays as it was).
        if let Some(progress) = kugou_sign_in.as_ref().map(signin::SignInWindow::progress)
            && progress != signin::Progress::Signing
        {
            log!("[kugou] sign-in window done: {progress:?}");
            kugou_sign_in = None;
        }
        // Kuwo Music's account: its own layer's (`/kuwo/health`), as KuGou's — the page that layer serves
        // (`/kuwo/login`) in a window of WestPlay's on the PC's desktop is the site's own way in (a mobile
        // number and its text message, or the account and its password), and the layer holds what it
        // signs in with; signing out is the layer's own route.
        if let Some(action) = config.accounts.kuwo.take() {
            match action {
                AccountAction::SignIn => {
                    if let Some(port) = netease_layer::PORTS
                        .iter()
                        .copied()
                        .find(|&port| netease_layer::health(port).is_some())
                    {
                        let address = format!("http://127.0.0.1:{port}/kuwo/login");
                        let opened = crate::webview::environment_for(&config.data_dir.join("webview2-kuwo"))
                            .and_then(|environment| signin::SignInWindow::open_at(&environment, &signin::KUWO, &address));
                        match opened {
                            Ok(window) => {
                                log!("[kuwo] sign-in window open at {address}");
                                kuwo_sign_in = Some(window);
                            }
                            Err(error) => log!("[kuwo] sign-in window didn't open: {error:?}"),
                        }
                    } else {
                        log!("[kuwo] sign-in: its layer isn't running");
                    }
                }
                AccountAction::SignOut => {
                    if let Some(port) = netease_layer::PORTS
                        .iter()
                        .copied()
                        .find(|&port| netease_layer::health(port).is_some())
                    {
                        let signed_out = netease_layer::kuwo_sign_out(port);
                        log!("[kuwo] signed out on its layer: {signed_out}");
                    }
                }
                AccountAction::Check => {}
            }
        }
        // 微信扫码：二维码在酷我自己的页里（窗口里那个「微信扫码登录」把它带过去），扫完码账号的
        // cookie 落在**这个窗口**的 profile 上，播放用的却是 layer——取出来交给它（`/kuwo/cookie`），
        // 成了就关窗。每两秒问一次窗口的 cookie：WebView2 是异步答的，问得太密只会堆请求。
        if let Some(window) = kuwo_sign_in.as_ref() {
            let now = std::time::Instant::now();
            if kuwo_cookies_at.is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(2)) {
                kuwo_cookies_at = Some(now);
                let taken = window.take_cookies();
                // 扫码走完会连着跳三站（微信 → `i.kuwo.cn` → `www.kuwo.cn/callback`），中间哪一站没落 cookie
                // 得能看出来，所以名字变了就记一行（值不记：那是账号）。
                let names: Vec<String> = taken
                    .as_deref()
                    .map(|cookies| {
                        cookies
                            .split(';')
                            .filter_map(|part| part.split('=').next())
                            .map(|name| name.trim().to_owned())
                            .filter(|name| !name.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if names != kuwo_cookie_names {
                    log!(
                        "[kuwo] window cookies: {}",
                        if names.is_empty() { "none".to_owned() } else { names.join(",") }
                    );
                    kuwo_cookie_names = names.clone();
                }
                let signed = names.iter().any(|name| matches!(name.as_str(), "kw_token" | "kwtoken" | "userid" | "sid"));
                if signed
                    && let Some(cookies) = taken.as_deref()
                    && let Some(port) = netease_layer::PORTS
                        .iter()
                        .copied()
                        .find(|&port| netease_layer::health(port).is_some())
                {
                    let signed_in = netease_layer::kuwo_cookie(port, cookies)
                        .and_then(|answer| answer.get("signedIn").and_then(|v| v.as_bool()));
                    match signed_in {
                        Some(true) => {
                            log!("[kuwo] the scan signed it in: the window's cookies are its layer's account");
                            kuwo_cookies_at = None;
                            kuwo_sign_in = None;
                        }
                        Some(false) => log!("[kuwo] the window's cookies aren't an account's yet"),
                        None => log!("[kuwo] the window's cookies couldn't be handed to its layer"),
                    }
                }
            }
        }
        // Kuwo Music's window: the page says it's signed in once the layer is (its own `/kuwo/health` is
        // what the status reads), and closes itself then — or a player closed it, and that's that.
        if let Some(progress) = kuwo_sign_in.as_ref().map(signin::SignInWindow::progress)
            && progress != signin::Progress::Signing
        {
            log!("[kuwo] sign-in window done: {progress:?}");
            kuwo_cookies_at = None;
            kuwo_sign_in = None;
        }
        // The companion's Bilibili, NetEase Cloud Music and QQ Music sign-ins: their own pages in a window on the
        // desktop, on the profiles the apps in the cab show them on (weblogin.rs).
        for (request, which) in [
            // Bilibili is *not* here: its app is the client of its own (bilibili.rs), on a
            // WebView2 profile of its own (`webview2-bilibili`), and signing in on another profile
            // would leave the cookies where the player's page never looks. Its account commands
            // go to that client, below.
            (&config.accounts.netease, weblogin::Site::Netease),
            (&config.accounts.qq_music, weblogin::Site::QqMusic),
        ] {
            if let Some(action) = request.take() {
                // The site's own page in the cabin, if it's open: its WebView2 environment (its cookies).
                // QQ Music's own player is that page for its site (its hidden page, on a profile of its
                // own): its environment, or the sign-in window would sign in on another profile and its
                // cookies would never reach the page that plays (owner 2026-11-16: signed in again at
                // every start).
                let open_in = if which == weblogin::Site::QqMusic {
                    qq_music.as_ref().map(|app| app.environment().clone())
                } else {
                    webapp
                        .as_ref()
                        .filter(|app| app.site() == which.app())
                        .map(|app| app.environment().clone())
                };
                // QQ Music's sign-out is done here, on its own page: a window of its own opened
                // `portal/profile.html` and signed nothing out — the account stayed where it was
                // (owner 2026-11-28). No window is opened for it any more.
                if action == AccountAction::SignOut && which == weblogin::Site::QqMusic {
                    // Signed out while its page still holds the account: `sign_out` drops the kept
                    // file, tells the page, and deletes the profile's own cookies (the account
                    // itself). Closed first — as it was until 2026-11-28 — that last step never ran,
                    // and the next page came back as the account just left.
                    let cleared = match qq_music.take() {
                        Some(app) => {
                            let cleared = app.sign_out().map_err(|error| error.message().to_owned());
                            app.close(&stage);
                            log!("[qq music] its player closed for the sign-out");
                            cleared
                        }
                        // No page to clear them through: its profile's cookie store goes instead, or
                        // the next page it opens signs the account back in (`forget_session` alone
                        // only drops WestPlay's own copy).
                        None => {
                            let user_data = config.data_dir.join("webview2-qq-music");
                            let kept = qq_music::QqMusic::forget_session(&user_data)
                                .map_err(|error| error.to_string());
                            let jar = qq_music::QqMusic::forget_profile_cookies(&user_data)
                                .map_err(|error| error.to_string());
                            kept.and(jar)
                        }
                    };
                    log!("[qq music] signed out: its session cleared ({cleared:?})");
                    // 页面跟着关了，没有谁会再说“已退出”：直接告诉车机，退出登录按钮按下就有反应
                    // （2026-11-28：按钮按了像没按）。伴侣窗口的账号页同理，不开窗口也能知道
                    // （`tell_signed_in`）。
                    qq_music_state = None;
                    qq_music_playback = None;
                    qq_music_early.clear();
                    let _ = webview.post_json(&qq_music::signed_out_message());
                    web_logins.tell_signed_in(which, false);
                    // 车机里那个应用按的退出：它没有页面就没人答复（一直转圈），退出后的匿名页立刻
                    // 起来——原先要等退出窗口关掉才起（`web_logins.take_reports`），现在没有窗口了。
                    if qq_music_back_after_sign_out {
                        qq_music_back_after_sign_out = false;
                        let _ = start_qq_music(&mut qq_music, &stage, &config);
                    }
                } else {
                // Asked without the player having asked (the companion's accounts page
                // opening): QQ Music's page is the one that knows whether the account is
                // signed in, so a page of its own that isn't running has to be started — its
                // reports then say it, and the companion shows what they say. Nothing opens on
                // the desktop for a look.
                // Not started for a check until 2026-11-26: the page is a whole site now
                // (`qq_music.rs` loads y.qq.com, not a blank document), and one made at every start
                // whose rendering competed with the game's cab screen. A page that isn't running
                // says nothing, and the companion reads that as "not checked yet" — the answer it
                // showed before the page was there.
                let _ = &qq_music;
                web_logins.command(which, action, open_in.as_ref());
                }
            }
        }
        // Bilibili's account commands go to its own client, whose page is the one that holds the
        // session (`bilibili.rs`, its `Command::SignIn` / `SignOut`).
        if let Some(action) = config.accounts.bilibili.take() {
            match action {
                // Asked without the player having asked (the companion's accounts page opening):
                // its page says whether it's signed in by itself, so only a page that isn't
                // running needs starting — no window on the desktop for a look.
                AccountAction::Check => {
                    let _ = start_bilibili(&mut bilibili, &stage, &config);
                }
                AccountAction::SignIn => {
                    if let Some(player) = start_bilibili(&mut bilibili, &stage, &config) {
                        let _ = player.command(&bilibili::Command::SignIn);
                    }
                }
                AccountAction::SignOut => {
                    if let Some(player) = start_bilibili(&mut bilibili, &stage, &config) {
                        let _ = player.command(&bilibili::Command::SignOut);
                    }
                }
            }
        }

        // Signed in: the app's page loads again, signed in as its window now is.
        for (which, done) in web_logins.take_reports() {
            if done == weblogin::Done::SignedIn
                && let Some(app) = &webapp
                && app.site() == which.app()
            {
                let _ = app.command(&webapp::Command::Reload);
            }
            // Signed out (in the companion, or in the site's own window): its player forgets the account
            // too, kept session and all — the other half of the sign-in below.
            if done == weblogin::Done::SignedOut && which == weblogin::Site::QqMusic {
                // `Ok` either way it's forgotten; the error shows only in the log.
                let cleared = match &qq_music {
                    Some(app) => app.sign_out().map_err(|error| error.message().to_owned()),
                    None => qq_music::QqMusic::forget_session(&config.data_dir.join("webview2-qq-music"))
                        .map_err(|error| error.to_string()),
                };
                log!("[qq music] signed out: its player forgot the account ({cleared:?})");
                // The app in the cab asked for the sign-out: its page is back, on the profile the
                // window just cleared, answering it as nobody (the anonymous feed) — without it the
                // app kept a spinner on every page, a page it can't start again itself (owner
                // 2026-11-28).
                if qq_music_back_after_sign_out {
                    qq_music_back_after_sign_out = false;
                    let _ = start_qq_music(&mut qq_music, &stage, &config);
                }
            }
            // Signed out of NetEase Cloud Music: its layer forgets the account too, or the cab
            // went on playing as the account the player just left.
            if done == weblogin::Done::SignedOut && which == weblogin::Site::Netease {
                if let Some(port) = netease_layer::PORTS
                    .iter()
                    .copied()
                    .find(|&port| netease_layer::health(port).is_some())
                {
                    let cleared = netease_layer::post_signout(port);
                    log!("[netease] signed out: its layer forgot the account ({cleared:?})");
                }
            }
            // NetEase Cloud Music's layer: its sign-in window's cookie goes to the layer, which
            // is what the cab's app actually plays from (`netease_layer`, POST /api/signin/cookie).
            // Without this the window signed in and the layer went on as nobody.
            if done == weblogin::Done::SignedIn && which == weblogin::Site::Netease {
                let taken = web_logins.take_cookies(weblogin::Site::Netease);
                log!(
                    "[netease] signed in: cookies {}",
                    taken.as_deref().map_or("none".to_owned(), |c| format!("{} chars", c.len()))
                );
                if let Some(cookies) = taken
                    && let Some(port) = netease_layer::PORTS
                        .iter()
                        .copied()
                        .find(|&port| netease_layer::health(port).is_some())
                {
                    let posted = netease_layer::post_cookie(port, &cookies);
                    log!("[netease] cookie posted: {posted:?}");
                }
            }
            // QQ Music's own player: its sign-in window's cookies go to its hidden page, which
            // re-sends them to the layer (its account pool then has them: qq_music.rs's `apply_cookies`).
            if done == weblogin::Done::SignedIn && which == weblogin::Site::QqMusic {
                let taken = web_logins.take_cookies(weblogin::Site::QqMusic);
                log!(
                    "[qq music] signed in: layer running {}, cookies {}",
                    qq_music.is_some(),
                    taken.as_deref().map_or("none".to_owned(), |c| format!("{} chars", c.len()))
                );
                match (&qq_music, taken) {
                    (Some(app), Some(cookies)) => {
                        let posted = app.apply_cookies(&cookies);
                        log!("[qq music] credential posted: {posted:?}");
                    }
                    // Its page isn't running (the player signed in from the companion before opening QQ
                    // Music in the cab): the cookies go to the file the page reads back as it starts, or
                    // the sign-in would be dropped and the app ask for one again (owner 2026-11-19).
                    (None, Some(cookies)) => {
                        log!("[qq music] its page isn't running yet: the credential is kept for when it is");
                        qq_music::QqMusic::remember_session(&config.data_dir.join("webview2-qq-music"), &cookies);
                    }
                    _ => {}
                }
            }
        }
        // The three sites, asked rather than remembered: each app knows from its own page
        // (Bilibili's and QQ Music's report it as they load, NetEase's layer answers its
        // `/api/health`), and every answer is a live one. Nothing is kept between runs —
        // a file that says "signed in" outlives the session it was written for, and the
        // companion showed "Sign in" for an account signed in all along ... or worse, the
        // other way round (owner 2026-11-24).
        status.web_logins = web_logins.state();
        {
            let mut now = status.web_logins;
            // Bilibili's page, through its own client: it reports as the page loads.
            if let Some(player) = &bilibili {
                now.bilibili.signing_in = bilibili_window_open || bilibili_confirming;
                if let Some(signed_in) = player.signed_in() {
                    now.bilibili.signed_in = Some(signed_in);
                }
            }
            // QQ Music's page, through its own client: it reports as the page loads. Not running
            // at all (the app hasn't opened it this run), its session on disk is the account it
            // would open with — kept when the account signed in, deleted when it signed out — so
            // that the accounts page doesn't say "未登录" for an account signed in all along
            // (owner 2026-11-28).
            match &qq_music {
                Some(player) => {
                    if let Some(signed_in) = player.signed_in() {
                        now.qq_music.signed_in = Some(signed_in);
                    }
                }
                None => {
                    if now.qq_music.signed_in.is_none()
                        && qq_music::QqMusic::recalls_session(
                            &config.data_dir.join("webview2-qq-music"),
                        )
                    {
                        now.qq_music.signed_in = Some(true);
                    }
                }
            }
            // NetEase's layer, which answers `/api/health` with it.
            if let Some((_port, signed_in, _nickname)) = netease_layer::PORTS
                .iter()
                .copied()
                .find_map(|port| netease_layer::health(port).map(|health| (port, health.0, health.1)))
            {
                now.netease.signed_in = Some(signed_in);
            }
            status.web_logins = now;
        }
        // KuGou Music's account, on the same layer's own route (`/kugou/health`): its app in the cab signs
        // in by a QR, so the layer is the one that holds it, and its answer is as live as NetEase's.
        // Kuwo Music's is the same layer's other pair of routes (`/kuwo/health`), and its sign-in page's
        // window decides whether it's signing in.
        let layer_port = netease_layer::PORTS
            .iter()
            .copied()
            .find(|&port| netease_layer::health(port).is_some());
        status.kugou_signed_in = layer_port.and_then(netease_layer::kugou);
        status.kugou_signing_in = kugou_sign_in.is_some();
        status.kuwo_signed_in = layer_port.and_then(netease_layer::kuwo);
        status.kuwo_signing_in = kuwo_sign_in.is_some();

        // Checked often so the game is picked up right away when it starts or switches GPU.
        if last_check.elapsed() >= Duration::from_millis(200) {
            last_check = Instant::now();
            // The game's window showing or not (minimised, on another desktop): the page pauses its music
            // meanwhile. Without a game, nothing is away.
            let shown = is_shown(bridge.bridge().plugin.pid.load(Ordering::Relaxed));
            if shown != game_shown {
                game_shown = shown;
                let _ = webview.post_json(&game_shown_message(shown));
            }
            let running = is_running(bridge.bridge().plugin.pid.load(Ordering::Relaxed));
            if running != game_running {
                game_running = running;
                welcome = NativeWelcome::default();
                waiting_for_welcome = false;
                if running {
                    // The page drops its screen state on exit. Resend the full
                    // snapshot on reconnect even when the same truck returns.
                    last_truck = None;
                    last_vehicle = None;
                    last_layout = None;
                    last_telemetry = None;
                    registered_truck = None;
                } else {
                    players_closing = true;
                    log!("the game closed: its web players are closed");
                    // Its plugin file is free now: a build's other than this one is put right without a restart.
                    plugin_checked = Some(Instant::now());
                    std::thread::spawn(keep_plugins_up_to_date);
                }
                let _ = webview.post_json(&game_message(running));
            }
            let pid = bridge.bridge().plugin.pid.load(Ordering::Relaxed);
            if pid != elevated_pid {
                elevated_pid = pid;
                // Only where Windows keeps WestPlay out of the game, looked at by the read and not by the token
                // (`reads_game`; upstream 3.0 fixes it the same way): the one case the player is told about, and
                // the one the game's route, guidance and weather are out in.
                game_elevated = pid != 0 && !reads_game(pid);
                if game_elevated {
                    log!("the game's memory is kept from WestPlay (run as administrator): its route, guidance or weather are out");
                }
            }
            let under_truckersmp = if !running {
                false
            } else if truckersmp || truckersmp_checked.elapsed() < TRUCKERSMP_CHECK_EVERY {
                truckersmp
            } else {
                truckersmp_checked = Instant::now();
                has_module(pid, TRUCKERSMP_MODULES)
            };
            let game_kind = westplay_setup::game::Kind::of_bridge(bridge.bridge().plugin.game.load(Ordering::Relaxed));
            if under_truckersmp != truckersmp || (truckersmp && game_kind != truckersmp_game) {
                if under_truckersmp != truckersmp {
                    log!("TruckersMP: {}", if under_truckersmp { "the game runs under it" } else { "not running" });
                }
                truckersmp = under_truckersmp;
                truckersmp_game = game_kind;
                let _ = webview.post_json(&truckersmp_message(truckersmp, truckersmp_game));
            }
            let wanted = game_adapter(&bridge);
            status.game_adapter = wanted.and_then(|luid| graphics::name_of(luid, &adapters));
            // The cab on another GPU than it's drawn on (the player's choice): WebView2 is started again on
            // it. The game's GPU is only reported: WestPlay doesn't follow it any more, so it never takes
            // the game's card for itself.
            let cab_wanted = graphics::choose(chosen_gpu.as_deref(), &adapters);
            if let (Some(now), Some(next)) = (cab_gpu, cab_wanted)
                && !graphics::same(now, next)
            {
                let name = graphics::name_of(next, &adapters).unwrap_or_default();
                log!("the cab moves to {name}");
                gpu_changed = true;
                break;
            }
            // The page keeps drawing, Windows' capture sends nothing: the visual stopped reaching it (a player's
            // screen froze on its last picture, 2026-11-28). Built anew, as an abandoned lock's pipeline is; one
            // built anew that still sends nothing waits longer each time, rather than rebuilding every few seconds.
            let turn = Instant::now();
            let continue_after = capture::STALL
                * match stall_rebuilds {
                    0 => 1,
                    1 => 3,
                    2 => 10,
                    _ => 20,
                };
            let stalled = pipeline
                .as_ref()
                .is_some_and(|p| p.capture.stalled(meter.page_draws(turn), turn, continue_after));
            if stalled {
                stall_rebuilds = stall_rebuilds.saturating_add(1);
                log!("the page keeps drawing, but Windows' capture sent almost no frame: capturing anew");
            }
            let needs_rebuild = match &pipeline {
                None => true,
                Some(p) => p.capture.broken() || stalled || wanted.is_some_and(|luid| !same_luid(luid, p.gpu.luid)),
            };
            if needs_rebuild {
                host.frame_generation.store(0, Ordering::Release);
                tap = None;
                pipeline = None;
                generation_counter = generation_counter.wrapping_add(1);
                let generation = ((std::process::id() & 0x00ff_ffff) << 8) | (generation_counter & 0xff);
                host.frame_seq.store(0, Ordering::Release);
                match build_pipeline(&stage, &bridge, wanted, generation) {
                    Ok(built) => {
                        startup::mark(if wanted.is_some() {
                            "host: capturing for the game's GPU"
                        } else {
                            "host: capturing (game not seen yet)"
                        });
                        host.frame_width.store(westplay_shared::SCREEN_WIDTH, Ordering::Relaxed);
                        host.frame_height.store(westplay_shared::FRAME_HEIGHT, Ordering::Relaxed);
                        host.frame_generation.store(generation, Ordering::Release);
                        status.adapter = Some(built.gpu.adapter_name.clone());
                        status.error = None;
                        built.capture.set_light(screen_light);
                        // A new capture comes at the standard rate: put the player's own on it.
                        built.capture.set_fps(config.settings.get().screen.refresh_rate.hz());
                        pipeline = Some(built);
                    }
                    Err(e) => status.error = Some(format!("capture pipeline failed: {e}")),
                }
            }
            if last_stats.elapsed() >= Duration::from_secs(1) {
                last_stats = Instant::now();
                let plugin = &bridge.bridge().plugin;
                let frames = pipeline.as_ref().map_or(0, |p| p.capture.frames.load(Ordering::Relaxed));
                // WestPlay's screen drawn, or the cab's mark in a tablet truck (the tablet itself isn't said there,
                // as it's drawn from outside the cab too): as the camera tells the cab drawn.
                let screen_frame = camera::drawn_frame(
                    plugin.screen_frame.load(Ordering::Relaxed),
                    plugin.cab_frame.load(Ordering::Relaxed),
                );
                let screen_age = plugin.heartbeat.load(Ordering::Relaxed).saturating_sub(screen_frame);
                status.frames_per_second = frames.saturating_sub(last_frames);
                status.dropped_total = pipeline.as_ref().map_or(0, |p| p.capture.dropped.load(Ordering::Relaxed));
                // A game that crashed leaves its pid and counters behind, frozen: alive is its heartbeat
                // moving.
                let alive = game_liveness.update(plugin.heartbeat.load(Ordering::Relaxed), Instant::now());
                status.game_connected = plugin.pid.load(Ordering::Relaxed) != 0 && alive && bridge.matches();
                status.coach_speakers = coach_sets
                    .as_ref()
                    .filter(|_| status.game_connected)
                    .map(|(_, passengers)| passengers.len() as u32);
                // No game seen at all: its plugin may be another build's (that's why it can't be seen), so it's
                // looked at every half minute — the one thing a player can't be expected to work out themselves.
                if !status.game_connected
                    && plugin_checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
                {
                    plugin_checked = Some(Instant::now());
                    std::thread::spawn(keep_plugins_up_to_date);
                }
                // A plugin of another version (the game still running from before an update): not used.
                if !bridge.matches() && plugin.pid.load(Ordering::Relaxed) != 0 {
                    status.error = Some("the game's WestPlay plugin is another version: restart the game".into());
                }
                status.game = status
                    .game_connected
                    .then(|| westplay_setup::game::Kind::of_bridge(plugin.game.load(Ordering::Relaxed)))
                    .flatten();
                if let Some(kind) = status.game {
                    music_watch.game(kind);
                }
                status.screen_drawing = status.game_connected && screen_frame != 0 && screen_age < 120;
                status.truck_supported = match plugin.truck_supported.load(Ordering::Relaxed) {
                    _ if !status.game_connected => None,
                    westplay_shared::TRUCK_SUPPORTED => Some(true),
                    westplay_shared::TRUCK_UNSUPPORTED => Some(false),
                    _ => None,
                };
                status.game_elevated = status.game_connected && game_elevated;
                // A game that isn't seen at all may be one with another build's plugin in it (the companion says
                // so, with what to do about it). A game that is seen has this build's, whatever the files say.
                status.plugin_outdated = !status.game_connected && PLUGIN_OUTDATED.load(Ordering::Relaxed);
                let mut profiles = vec![(performance::Profile::Cab, webview.environment())];
                if let Some(spotify) = &spotify {
                    profiles.push((performance::Profile::Spotify, spotify.view().environment()));
                }
                if let Some(apple_music) = &apple_music {
                    profiles.push((performance::Profile::AppleMusic, apple_music.view().environment()));
                }
                if let Some(app) = &webapp {
                    profiles.push((performance::Profile::WebApp(app.site().name()), app.view().environment()));
                }
                let sample = status.game_connected.then(|| performance::Sample {
                    game_frames: plugin.heartbeat.load(Ordering::Relaxed),
                    in_view: status.screen_drawing,
                    sent: frames,
                    captured: pipeline.as_ref().map_or(0, |p| p.capture.arrived.load(Ordering::Relaxed)),
                    woke: pipeline.as_ref().map_or(0, |p| p.capture.woke.load(Ordering::Relaxed)),
                    waited: status.dropped_total,
                });
                meter.second(Instant::now(), sample, &webview, &profiles);
                (config.on_status)(&status);
                last_frames = frames;
            }
        }

        let customize_version = config.customize_changed.load(Ordering::Acquire);
        if customize_posted != Some(customize_version) {
            customize_posted = Some(customize_version);
            let (dir, list) = (customize_dir.clone(), customize_list.clone());
            std::thread::spawn(move || {
                let _ = list.send(customize_list_message(&customize::list(&dir)));
            });
        }
        while let Ok(message) = customize_listed.try_recv() {
            let _ = webview.post_json(&message);
            customize_message = Some(message);
        }

        if applied_settings != Some(config.settings.generation()) {
            applied_settings = Some(config.settings.generation());
            let enabled = config.settings.get().mobile_web_ui;
            if mobile_enabled != enabled {
                mobile_enabled = enabled;
                status.mobile_web_ui = if enabled {
                    match lan::Lan::start(config.width, config.height) {
                        Ok(server) => {
                            let pairing_url = server.pairing_url();
                            lan = Some(server);
                            MobileWebUiStatus::Running { pairing_url }
                        }
                        Err(error) => MobileWebUiStatus::Error { message: error.to_string() },
                    }
                } else {
                    lan = None;
                    tap = None;
                    MobileWebUiStatus::Off
                };
                (config.on_status)(&status);
            }
            // The player may have chosen another GPU: the list again too (an external GPU plugged in).
            let graphics = config.settings.get().graphics;
            if graphics.gpu != chosen_gpu {
                chosen_gpu = graphics.gpu;
                adapters = graphics::adapters();
                status.adapters = adapters.clone();
            }
            let interaction = config.settings.get().interaction;
            pointer.set_sensitivity(interaction.sensitivity.get());
            host.interaction_key.store(interaction.key.virtual_key(), Ordering::Release);
            let toggle = interaction.mode == settings::InteractionMode::Toggle;
            host.interaction_toggle.store(u32::from(toggle), Ordering::Release);
            for (slot, value) in host.keybinds.iter().zip(config.settings.get().keybinds.bridge_values()) {
                slot.store(value, Ordering::Release);
            }
            host.tablet_first.store(u32::from(config.settings.get().screen.tablet_first), Ordering::Release);
            // WestPlay's page on the instrument cluster: the plugin fills the cluster's texture while it's on, and
            // the frame's bottom half is drawn (nothing drawn there leaves it transparent over the game's own).
            let cluster = config.settings.get().screen.cluster;
            if cluster && cluster_view.is_none()
                && let Content::Folder { root, .. } = &config.content
            {
                match cluster_webview(&stage, &webview, root, &maps_dir) {
                    Ok(view) => cluster_view = Some(view),
                    Err(error) => log!("cluster: its page couldn't start: {error}"),
                }
            }
            let mut shown = cluster && cluster_view.is_some();
            if let Some(view) = &cluster_view
                && let Err(error) = view.set_drawn(shown)
            {
                log!("cluster: unable to change visibility: {error}");
                shown = false;
            }
            cluster_visible = stage.show_cluster(shown).is_ok() && shown;
            // The screen's refresh rate (Settings › Appearance): what the capture publishes at from here on, and what
            // the pages on the stage are drawn at (the others at their own few frames a second, webview.rs).
            let rate = config.settings.get().screen.refresh_rate;
            webview::set_stage_pace(rate.hz());
            if let Some(pipeline) = &pipeline {
                pipeline.capture.set_fps(rate.hz());
            }
            let _ = webview.post_json(&settings_message(&config.settings.get()));
        }
        if let Some(server) = &lan {
            let error = if !server.running() {
                Some("The LAN listener stopped.".into())
            } else if tap.as_ref().is_some_and(lan::Tap::failed) {
                Some("The LAN capture worker stopped.".into())
            } else if let Some(pipeline) = &pipeline
                && tap.is_none()
            {
                match lan::Tap::new(&pipeline.gpu, config.width, config.height, server.shared()) {
                    Ok(created) => {
                        tap = Some(created);
                        None
                    }
                    Err(error) => Some(format!("LAN capture: {error}")),
                }
            } else {
                None
            };
            if let Some(message) = error {
                lan = None;
                tap = None;
                status.mobile_web_ui = MobileWebUiStatus::Error { message };
                (config.on_status)(&status);
            }
        }
        // Over Safari's tab shown, the mouse is its page's; over a streaming site's page (the web app), that
        // page's (no covers and no zoom of its own: the wheel's zoom goes to the page itself, below).
        let web = safari.as_ref().and_then(|browser| {
            browser.shown().map(|(shown, view)| pointer::WebArea {
                view,
                area: safari::Rect { x: shown.x, y: shown.y, width: shown.width as f32, height: shown.height as f32 },
                covers: &shown.covers,
                // CSS pixels of the page: its window's pixel ratio and its scale in it.
                zoom: browser.page_zoom(shown.tab).unwrap_or(shown.zoom),
            })
        });
        let placed = webapp.as_ref().and_then(|app| {
            app.place().map(|(x, y, width, height)| pointer::WebArea {
                view: app.view(),
                area: safari::Rect { x, y, width: width as f32, height: height as f32 },
                covers: &[],
                zoom: 1.0,
                // DevTools, as 2.3.0 gives it: its `mouseWheel` reaches the page's own list scrolling and its
                // events are asynchronous (2.2.2's `send_mouse` here left Bilibili's lists unmoved and its
                // videos unopened; owner 2026-11-13). The coordinates are the page's CSS pixels, hence `zoom`.
            })
        });
        let web = web.or(placed);
        let mouse = pointer.update(&bridge.bridge().plugin.pointer, &webview, web, false);
        // The right Ctrl with the wheel over a site's page: its own pixels larger or smaller, the player's own
        // zoom on top of the fit (`webapp::WebApp::zoom_by`; only while the right Ctrl is held: the left one is
        // the game's, with the wheel, for the gearbox).
        if mouse.zoom != 0
            && let Some(app) = &webapp
        {
            app.zoom_by(mouse.zoom);
        }
        cursor.follow(mouse, Instant::now());
        // Only send positions to the software fallback. Native painting needs no WebView round trip.
        let drawn = pipeline.as_ref().is_some_and(|p| p.capture.draws_cursor());
        let point = (!drawn && mouse.active).then_some((mouse.x, mouse.y, mouse.pressed));
        if cursor_told != Some((drawn, point)) && webview.post_json(&cursor_message(drawn, point)).is_ok() {
            cursor_told = Some((drawn, point));
        }
        // Use the same STA and WebView route as the in-game pointer, with a separate gesture state.
        if let Some(server) = &lan {
            let pointer = remote_pointer.get_or_insert_with(|| Pointer::new(page_place.width, page_place.height));
            let session = server.session();
            if session != remote_session || remote_place != page_place {
                pointer.remote_touch(lan::Phase::Cancel, 0.0, 0.0, &webview, web);
                pointer.set_size(page_place.width, page_place.height);
                remote_session = session;
                remote_place = page_place;
            }
            for _ in 0..lan::Lan::max_touch_batch() {
                let Some(touch) = server.next_touch() else { break };
                if touch.session == session
                    && server.session() == session
                    && let Some((x, y)) = touch.on_page(config.width, config.height, page_place)
                {
                    pointer.remote_touch(touch.phase, x, y, &webview, web);
                }
            }
        } else if let Some(mut pointer) = remote_pointer.take() {
            pointer.remote_touch(lan::Phase::Cancel, 0.0, 0.0, &webview, web);
        }
        // The player's keybinds pressed (and the volume keys held) in the game: the page acts on each.
        for keybind in Keybind::ALL {
            let plugin = &bridge.bridge().plugin;
            for (counts, told, held) in [
                (&plugin.keybind_presses, &mut keybind_presses, false),
                (&plugin.keybind_holds, &mut keybind_holds, true),
            ] {
                let count = counts[keybind as usize].load(Ordering::Acquire);
                let new = count.wrapping_sub(told[keybind as usize]);
                told[keybind as usize] = count;
                // More at once than a player presses in a moment: another plugin's count (the game restarted).
                if new <= MOST_KEYBIND_PRESSES {
                    for _ in 0..new {
                        let _ = webview.post_json(&keybind_message(keybind, held));
                    }
                }
            }
        }
        // The cluster's own key (I) pressed while WestPlay draws the truck's cluster: its page flips its middle, the
        // map or the song Now Playing shows.
        let toggles = bridge.bridge().plugin.cluster_toggles.load(Ordering::Acquire);
        // The cluster consumes a cumulative count. A lower value after a restart resets its baseline.
        if toggles != cluster_toggles {
            cluster_toggles = toggles;
            let _ = webview.post_json(&cluster_toggle_message(toggles));
        }

        while let Ok(update) = route_watch.updates.try_recv() {
            // The ways through a route's junctions come later: only for the route still shown.
            if let RouteUpdate::Paths { id, .. } = &update
                && route_number != Some(*id)
            {
                continue;
            }
            let message = route_message_for(&update);
            match update {
                RouteUpdate::Next(index) => {
                    traffic_lights.set_route_next(index);
                    route_next_message = Some(message.clone());
                }
                RouteUpdate::Paths { .. } => route_paths_message = Some(message.clone()),
                RouteUpdate::Offered { .. } => {}
                RouteUpdate::Route { id, nodes, waypoints, .. } => {
                    route_number = Some(id);
                    route_uids = Some(nodes.iter().map(|node| node.uid).collect());
                    route_waypoints = waypoints;
                    traffic_lights.set_route(nodes.iter().map(|node| node.position).collect());
                    (route_message, route_paths_message, route_next_message) = (Some(message.clone()), None, None);
                }
                RouteUpdate::None => {
                    route_number = None;
                    route_uids = None;
                    route_waypoints.clear();
                    traffic_lights.clear_route();
                    (route_message, route_paths_message, route_next_message) = (Some(message.clone()), None, None);
                }
            }
            let _ = webview.post_json(&message);
            // The player's stops along it, after the route itself (the page finds them in it).
            if route_message.as_deref() == Some(message.as_str()) {
                let hidden = following.as_ref().map(|follow| follow.handover.handed()).unwrap_or_default();
                let stops = stops_message(
                    route_number,
                    route_uids.as_deref(),
                    &route_waypoints,
                    &[hidden, &held_vias].concat(),
                );
                let _ = webview.post_json(&stops);
                route_stops_message = Some(stops);
            }
        }

        while let Ok(weather) = weather_watch.updates.try_recv() {
            let message = weather_message_for(weather);
            let _ = webview.post_json(&message);
            weather_message = Some(message);
        }

        while let Ok(update) = map_watch.updates.try_recv() {
            if map_shown != (update.folder.clone(), update.built) {
                map_shown = (update.folder.clone(), update.built);
                let _ = webview.post_json(&maps::map_message(map_shown.0.as_deref(), map_shown.1));
                (status.map_folder, status.map_built) = map_shown.clone();
                (config.on_status)(&status);
            }
            if status.map != update.status || status.profile_maps != update.profiles {
                status.map = update.status;
                status.profile_maps = update.profiles;
                (config.on_status)(&status);
            }
        }

        while let Ok((kind, rules)) = player_watch.receivers.try_recv() {
            if receiver_game != Some(kind) {
                bundled = westplay_setup::game_mod::bundled_receivers(kind);
                receiver_game = Some(kind);
            }
            registered_truck = None;
            receivers = rules;
            let message = receivers_message(&receivers);
            let _ = webview.post_json(&message);
            receiver_message = Some(message);
        }
        while let Ok(player) = player_watch.updates.try_recv() {
            bus_schedule = player.bus.clone();
            stop_names = player.stops.clone();
            player_messages = player_messages_for(&player);
            for message in &player_messages {
                let _ = webview.post_json(message);
            }
        }
        while let Ok(found) = player_watch.speakers.try_recv() {
            part_speakers = Some(found);
        }
        if let Some((folder, listing)) = music_watch.take() {
            if folder != music_dir {
                if let Some(player) = &music_player {
                    let _ = player.serve(folder.as_deref());
                }
                music_dir = folder;
            }
            let _ = webview.post_json(&listing);
            music_listing = Some(listing);
        }

        for message in webview.take_page_messages() {
            match parse_page_message(&message) {
                // The page announces itself when it (re)loads; it missed everything sent before, so send the
                // current state again (some of it is otherwise only sent when it changes).
                Some(PageMessage::Ready) => {
                    // A page loaded anew asks again if it wants it.
                    spectrum = false;
                    cursor_told = None;
                    startup::mark("page: running (its scripts loaded)");
                    last_telemetry = None;
                    fatigue_sent = None;
                    last_truck = None;
                    last_vehicle = None;
                    last_job = None;
                    last_trailer = None;
                    last_coach = None;
                    last_bus = None;
                    last_layout = None;
                    typing_state = None;
                    ime_takes_keys = false;
                    qq_music_early.clear();
                    let _ = webview.post_json(&cluster_toggle_message(cluster_toggles));
                    let route = route_message
                        .iter()
                        .chain(&route_stops_message)
                        .chain(&route_paths_message)
                        .chain(&route_next_message);
                    let _ = webview.post_json(&game_shown_message(game_shown));
                    let _ = webview.post_json(&game_message(game_running));
                    let _ = webview.post_json(&truckersmp_message(truckersmp, truckersmp_game));
                    let _ = webview.post_json(&maps::map_message(map_shown.0.as_deref(), map_shown.1));
                    if spotify.is_some() {
                        let _ = webview.post_json(&spotify::state_message(spotify_state.as_ref(), spotify_signing_in));
                        if let Some(playback) = &spotify_playback {
                            let _ = webview.post_json(playback);
                        }
                    }
                    if apple_music.is_some() {
                        let signing_in = apple_music_window_open || apple_music_confirming;
                        let message = apple_music::state_message(apple_music_state.as_ref(), signing_in);
                        let _ = webview.post_json(&message);
                        if let Some(playback) = &apple_music_playback {
                            let _ = webview.post_json(playback);
                        }
                    }
                    if youtube_music.is_some() {
                        let signing_in = youtube_music_window_open || youtube_music_confirming;
                        let message = youtube_music::state_message(youtube_music_state.as_ref(), signing_in);
                        let _ = webview.post_json(&message);
                        if let Some(playback) = &youtube_music_playback {
                            let _ = webview.post_json(playback);
                        }
                    }
                    if let Some(listing) = &music_listing {
                        let _ = webview.post_json(listing);
                    }
                    if music_player.is_some()
                        && let Some(playback) = &music_player_playback
                    {
                        let _ = webview.post_json(playback);
                    }
                    if radio.is_some()
                        && let Some(playback) = &radio_playback
                    {
                        let _ = webview.post_json(playback);
                    }
                    if safari.is_some() {
                        for message in safari_tabs.values() {
                            let _ = webview.post_json(message);
                        }
                        let message = safari::Report::Playing(safari_playing).message();
                        let _ = webview.post_json(&message);
                    }
                    let _ = webview.post_json(&settings_message(&config.settings.get()));
                    if let Some(message) = &customize_message {
                        let _ = webview.post_json(message);
                    }
                    if let Some(message) = &webapp_message {
                        let _ = webview.post_json(message);
                    }
                    if youtube_window_open {
                        let _ = webview.post_json(&youtube::sign_in_message(true));
                    }
                    if bilibili_window_open {
                        let _ = webview.post_json(&bilibili::sign_in_message(true));
                    }
                    let all = player_messages
                        .iter()
                        .chain(&receiver_message)
                        .chain(route)
                        .chain(&weather_message)
                        .chain(&youtube_message)
                        .chain(&youtube_account_message)
                        .chain(&bilibili_message)
                        .chain(&bilibili_account_message)
                        .chain(&qq_music_state)
                        .chain(&qq_music_playback);
                    for message in all {
                        let _ = webview.post_json(message);
                    }
                }
                Some(PageMessage::Westplay { open }) => {
                    if status.westplay_open != Some(open) {
                        status.westplay_open = Some(open);
                        (config.on_status)(&status);
                    }
                }
                Some(PageMessage::Startup { stage }) => startup::mark(&format!("page: {stage}")),
        Some(PageMessage::Log { text }) => log!("cabin: {text}"),
                Some(PageMessage::TruckStrip { strip }) => {
                    let mut settings = config.settings.get();
                    if settings.screen.truck_strip != strip {
                        settings.screen.truck_strip = strip;
                        config.settings.set(settings.clone());
                        (config.on_settings)(&settings);
                    }
                }
                Some(PageMessage::RefreshRate { rate }) => {
                    let mut settings = config.settings.get();
                    if settings.screen.refresh_rate != rate {
                        settings.screen.refresh_rate = rate;
                        // 3.0 的「卡车屏幕」页读的是 `graphics.frameRate`：两个字段并且写着，免得对不上。
                        settings.graphics.frame_rate = rate.into();
                        config.settings.set(settings.clone());
                        (config.on_settings)(&settings);
                    }
                }
                Some(PageMessage::Cluster { on }) => {
                    let mut settings = config.settings.get();
                    if settings.screen.cluster != on {
                        settings.screen.cluster = on;
                        config.settings.set(settings.clone());
                        (config.on_settings)(&settings);
                    }
                }
                Some(PageMessage::TrafficLights { on }) => traffic_lights.set_enabled(on),
                Some(PageMessage::Ime { on }) => {
                    if ime_takes_keys != on {
                        log!(
                            "webapp: the cabin's input method {} the player's keys",
                            if on { "takes" } else { "lets go of" }
                        );
                    }
                    ime_takes_keys = on;
                }
                Some(PageMessage::Spectrum { on }) => spectrum = on,
                Some(PageMessage::Brightness { level }) => {
                    screen_light = brightness::light(level);
                    if let Some(pipeline) = &pipeline {
                        pipeline.capture.set_light(screen_light);
                    }
                }
                // The page's own guess, only where the frame isn't read (the page drawing its own cursor).
                Some(PageMessage::CursorLight { light }) => {
                    if !pipeline.as_ref().is_some_and(|pipeline| pipeline.capture.light_under().is_some()) {
                        cursor.set_light(light, Instant::now());
                    }
                }
                Some(PageMessage::CursorArea { area }) => cursor.set_area(Some(area)),
                Some(PageMessage::Equalizer { equalizer: curve, custom }) => {
                    let mut settings = config.settings.get();
                    // The cab's tone only: the companion's coach choice kept.
                    let sound = settings::SoundSettings { equalizer: curve.clamped(), custom, ..settings.sound };
                    equalizer = sound.playing();
                    if settings.sound != sound {
                        settings.sound = sound;
                        config.settings.set(settings.clone());
                        (config.on_settings)(&settings);
                    }
                }
                Some(PageMessage::Spatial { on }) => {
                    spatial = on;
                    let mut settings = config.settings.get();
                    if settings.sound.spatial != on {
                        settings.sound.spatial = on;
                        config.settings.set(settings.clone());
                        (config.on_settings)(&settings);
                    }
                }
                Some(PageMessage::Wallpaper { id }) => {
                    let mut settings = config.settings.get();
                    if settings.look.wallpaper.as_deref() != Some(id.as_str()) && id.len() <= 300 {
                        settings.look.wallpaper = Some(id);
                        config.settings.set(settings.clone());
                        (config.on_settings)(&settings);
                    }
                }
                Some(PageMessage::Youtube { command }) => {
                    if command == youtube::Command::Close {
                        if let Some(closing) = youtube.take() {
                            closing.close(&stage);
                        }
                        youtube_message = None;
                        youtube_account_message = None;
                        youtube_confirming = false;
                        if youtube_window_open {
                            youtube_window_open = false;
                            let _ = webview.post_json(&youtube::sign_in_message(false));
                        }
                        let _ = webview.post_json(&youtube::state_message(None));
                    } else if youtube.is_none() && matches!(command, youtube::Command::Hide) {
                        // Nothing to hide: YouTube isn't running (a page reloading says it anyway).
                    } else if let Some(player) = start_youtube(&mut youtube, &stage, &config) {
                        if matches!(command, youtube::Command::Show { .. })
                            && let Some(other) = &bilibili
                        {
                            let _ = other.command(&bilibili::Command::Hide);
                        }
                        let _ = player.command(&command);
                        // YouTube Music shares the sign-in: its page again, signed out.
                        if command == youtube::Command::SignOut
                            && let Some(music) = &youtube_music
                        {
                            let _ = music.reload();
                        }
                    }
                }
                Some(PageMessage::Bilibili { command }) => {
                    if command == bilibili::Command::Close {
                        if let Some(closing) = bilibili.take() {
                            closing.close(&stage);
                        }
                        bilibili_message = None;
                        bilibili_account_message = None;
                        bilibili_confirming = false;
                        if bilibili_window_open {
                            bilibili_window_open = false;
                            let _ = webview.post_json(&bilibili::sign_in_message(false));
                        }
                        let _ = webview.post_json(&bilibili::state_message(None));
                    } else if bilibili.is_none() && matches!(command, bilibili::Command::Hide) {
                        // Nothing to hide: Bilibili isn't running (a page reloading says it anyway).
                    } else {
                        // Only showing a picture displaces the other one. A background skip just loads a video.
                        if matches!(command, bilibili::Command::Show { .. })
                            && let Some(other) = &youtube
                        {
                            let _ = other.command(&youtube::Command::Hide);
                        }
                        if let Some(player) = start_bilibili(&mut bilibili, &stage, &config) {
                            let _ = player.command(&command);
                        }
                    }
                }
                Some(PageMessage::Spotify { command }) => {
                    if spotify.is_none() && matches!(command, spotify::Command::Pause) {
                        // Nothing to pause: Spotify isn't running.
                    } else if let Some(player) = start_spotify(&mut spotify, &stage, &config) {
                        let _ = player.command(&command);
                    }
                }
                Some(PageMessage::AppleMusic { command }) => {
                    if apple_music.is_none() && matches!(command, apple_music::Command::Pause) {
                        // Nothing to pause: Apple Music isn't running.
                    } else if let Some(player) = start_apple_music(&mut apple_music, &stage, &config) {
                        let _ = player.command(&command);
                    }
                }
                Some(PageMessage::YoutubeMusic { command }) => {
                    if youtube_music.is_none() && matches!(command, youtube_music::Command::Pause) {
                        // Nothing to pause: YouTube Music isn't running.
                    } else if let Some(player) = start_youtube_music(&mut youtube_music, &stage, &config) {
                        let _ = player.command(&command);
                        // YouTube shares the sign-in: its page again, signed out.
                        if command == youtube_music::Command::SignOut
                            && let Some(youtube) = &youtube
                        {
                            let _ = youtube.reload();
                        }
                    }
                }
                Some(PageMessage::WebApp { command }) => match command {
                    webapp::Command::Close => {
                        if let Some(app) = webapp.take() {
                            app.close(&stage);
                        }
                        webapp_message = None;
                        webapp_selected = 0;
                        bridge.bridge().typing.selection.store(0, Ordering::Release);
                        let _ = webview.post_json(&webapp::state_message(None));
                    }
                    webapp::Command::Open { site } => {
                        // One site at a time: another closes the one running (signed in as it was: its
                        // WebView2 profile stays).
                        if webapp.as_ref().is_some_and(|app| app.site() != site) {
                            if let Some(closing) = webapp.take() {
                                closing.close(&stage);
                            }
                        }
                        if let Some(app) = start_webapp(&mut webapp, site, &stage, &config) {
                            let message = webapp::state_message(Some(&app.state()));
                            let _ = webview.post_json(&message);
                            webapp_message = Some(message);
                        }
                    }
                    command => {
                        if let Some(app) = &webapp {
                            let _ = app.command(&command);
                            // Hidden (the app left the screen): the page's field, if any, lets the keyboard go.
                            if matches!(command, webapp::Command::Hide) {
                                webapp_selected = 0;
                                bridge.bridge().typing.selection.store(0, Ordering::Release);
                            }
                        }
                    }
                },
                Some(PageMessage::Player { command }) => {
                    if music_player.is_none() && matches!(command, music_folder::Command::Pause) {
                        // Nothing to pause: Player's player isn't running.
                    } else if let Some(player) = start_music_player(&mut music_player, &stage, &config, music_dir.as_deref()) {
                        let _ = player.command(&command);
                    }
                }
                Some(PageMessage::Radio { command }) => {
                    if radio.is_none() && matches!(command, radio::Command::Pause { .. }) {
                        // Nothing to pause: Radio isn't running.
                    } else if let Some(player) = start_radio(&mut radio, &stage, &config) {
                        player.command(&command);
                    }
                }
                // NetEase Cloud Music's layer: where it is, and asking it to forget the account.
                Some(PageMessage::NeteasePort) => {
                    let _ = webview.post_json(&netease.message());
                }
                Some(PageMessage::NeteaseSignOut) => {
                    if let Some(port) = netease.port() {
                        netease_music::sign_out(port);
                        let _ = webview.post_json(&netease.message());
                    }
                }
                Some(PageMessage::QqMusic { command }) => {
                    log!("[qq music] command from the page: {command:?}");
                    if qq_music.is_none() {
                        // The app's own questions come before its Start (it asks as it first draws):
                        // kept, and asked again once the page is up (qq_music.rs's `unanswered` does
                        // that for a page that reloads; here nothing was running yet to ask it).
                        match &command {
                            qq_music::Command::Start => {
                                if let Some(app) = start_qq_music(&mut qq_music, &stage, &config) {
                                    let _ = app.command(&command);
                                    for waiting in qq_music_early.drain(..) {
                                        let _ = app.command(&waiting);
                                    }
                                }
                            }
                            qq_music::Command::Ask { .. } => qq_music_early.push(command),
                            // The sign-in window is the host's, not the hidden page's: asked for even
                            // with no page running yet (its cookies are what the page is for).
                            qq_music::Command::SignIn => {
                                config.accounts.qq_music.request(AccountAction::SignIn);
                            }
                            qq_music::Command::SignOut => {
                                config.accounts.qq_music.request(AccountAction::SignOut);
                            }
                            // A control with nothing playing: nothing to tell.
                            _ => {}
                        }
                        continue;
                    }
                    if let Some(app) = qq_music.as_ref() {
                        let _ = app.command(&command);
                    }
                    // The site's own sign-in window: the host's (weblogin.rs), not the hidden page's
                    // (qq_music.rs's `for_page` leaves SignIn out). Its cookies come back to the page
                    // once it's done.
                    if matches!(command, qq_music::Command::SignIn) {
                        config.accounts.qq_music.request(AccountAction::SignIn);
                    }
                    // Signed out from the app's own bar: the host's sign-out window (weblogin.rs's
                    // `QQ_MUSIC_OUT`), and the sign-out block below closes this page and clears what it
                    // kept — then starts a fresh one on the cleared profile, so the app in the cab is
                    // never left with no page to answer it (owner 2026-11-28).
                    if matches!(command, qq_music::Command::SignOut) {
                        config.accounts.qq_music.request(AccountAction::SignOut);
                        // Its page is closed for the sign-out (the block above, which clears what it
                        // kept): this one is back when the window is done.
                        qq_music_back_after_sign_out = true;
                    }
                }
                Some(PageMessage::Safari { command }) => {
                    // Nothing to hide, pause or fade with Safari not running.
                    let idle = matches!(
                        command,
                        safari::Command::Hide { .. }
                            | safari::Command::Pause
                            | safari::Command::Level { .. }
                            | safari::Command::Appearance { .. }
                    );
                    if !(safari.is_none() && idle)
                        && let Some(browser) = start_safari(&mut safari, &config, &webview)
                        && let Err(e) = browser.command(&stage, &command)
                    {
                        log!("[safari] couldn't do what the cab asked: {e}");
                    }
                }
                Some(PageMessage::Typing { selection }) => {
                    // While the site's page has the field (WebApp's), the cabin's keyboard is typing into that
                    // page: its selection numbers aren't the page's, so the host's own stands (the game's keys
                    // are let through by it).
                    if webapp_selected == 0 {
                        bridge.bridge().typing.selection.store(selection, Ordering::Release);
                    }
                }
                Some(PageMessage::Routes { id, node, also }) => {
                    let to = u64::from_str_radix(&node, 16).unwrap_or(0);
                    let also = also.as_deref().and_then(|node| u64::from_str_radix(node, 16).ok());
                    match (&map_shown.0, &last_telemetry) {
                        (Some(folder), Some(t)) => {
                            planner.ask(id, &maps_dir, folder, (t.x as f32, t.z as f32, t.heading), to, also)
                        }
                        _ => {
                            let _ = webview.post_json(
                                &serde_json::json!({ "type": "routes", "id": id, "routes": [] }).to_string(),
                            );
                        }
                    }
                }
                Some(PageMessage::Route { id, action, node }) => {
                    let node = node.as_deref().and_then(|node| u64::from_str_radix(node, 16).ok()).unwrap_or(0);
                    let block = &bridge.bridge().route;
                    following = None;
                    if let Some(overtaken) = route_changes.ask(block, id, action.into(), node, &[], Instant::now()) {
                        let _ = webview.post_json(&overtaken);
                    }
                }
                Some(PageMessage::Detours { id, nodes }) => {
                    // The trip's end: the last map node of the game's route.
                    let end = route_uids.as_ref().and_then(|uids| uids.iter().rev().find(|&&uid| uid != 0).copied());
                    let stops = nodes.iter().map(|node| u64::from_str_radix(node, 16).unwrap_or(0)).collect();
                    if let (Some(folder), Some(t), Some(end)) = (&map_shown.0, &last_telemetry, end) {
                        planner.ask_detours(id, &maps_dir, folder, (t.x as f32, t.z as f32, t.heading), end, stops);
                    }
                }
                Some(PageMessage::Follow { id, index }) => {
                    let picked = planner.last.as_ref().filter(|last| last.id == id).and_then(|last| {
                        Some((
                            last.routes.get(index)?.clone(),
                            last.roads.get(index)?.clone(),
                            last.positions.get(index)?.clone(),
                        ))
                    });
                    match picked {
                        Some((picked, roads, positions)) if picked.len() > 1 => {
                            let end = picked[picked.len() - 1];
                            let block = &bridge.bridge().route;
                            let _ = route_changes.ask(
                                block,
                                id | FOLLOWING,
                                westplay_shared::RouteAction::Follow,
                                end,
                                &[],
                                Instant::now(),
                            );
                            let handover = handover::Handover::new(picked, roads, &positions);
                            // The last hand-over's waypoints go as this one sets the game's (without them).
                            held_vias.clear();
                            following = Some(Following { id, handover, positions, answered: None });
                        }
                        _ => {
                            let _ = webview.post_json(&followed_message(id, false, "unexpected"));
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(routes) = planner.answer() {
            let _ = webview.post_json(&routes);
            if let Some(last) = &planner.last {
                route_watch.offer(last.id, &last.routes, &last.positions);
            }
        }
        if let Some(detours) = planner.detours() {
            let _ = webview.post_json(&detours);
        }
        if let Some(answer) = route_changes.answer(&bridge.bridge().route, Instant::now()) {
            let reply: serde_json::Value = serde_json::from_str(&answer).unwrap_or_default();
            let id = reply["id"].as_u64().unwrap_or(0) as u32;
            if id & FOLLOWING == 0 {
                let _ = webview.post_json(&answer);
            } else if let Some(follow) = following.as_mut().filter(|follow| follow.id == id & !FOLLOWING) {
                // Handing a route over: once the game has it, its new route is compared (below).
                match reply["answer"].as_str() {
                    Some("done") => follow.answered = Some((Instant::now(), route_number)),
                    other => {
                        let _ = webview.post_json(&followed_message(follow.id, false, other.unwrap_or("noAnswer")));
                        following = None;
                    }
                }
            }
        }
        // The game's route after handing one over: follows the one picked, or is held to it by another
        // waypoint, or the game won't (handover.rs).
        if let Some(follow) = following.as_mut()
            && let Some((since, before)) = follow.answered
        {
            if route_number != before
                && let Some(game) = &route_uids
            {
                let step = follow.handover.read(game);
                let picked = follow.handover.picked();
                let end = picked[picked.len() - 1];
                let block = &bridge.bridge().route;
                match step {
                    handover::Step::Follows => {
                        log!("route handed over: the game follows it ({} waypoints)", follow.handover.handed().len());
                        let _ = webview.post_json(&followed_message(follow.id, true, "done"));
                        // Its waypoints stay in the game's route: never the player's stops.
                        held_vias = follow.handover.handed().to_vec();
                        let stops = stops_message(route_number, route_uids.as_deref(), &route_waypoints, &held_vias);
                        let _ = webview.post_json(&stops);
                        route_stops_message = Some(stops);
                        following = None;
                    }
                    handover::Step::GivesUp => {
                        log!("route handed over: the game takes its own way");
                        held_vias.clear();
                        // Its own way, with none of the waypoints that tried to hold it (owner 2026-10-21: they
                        // were left in the game).
                        if !follow.handover.handed().is_empty() {
                            let _ = route_changes.ask(
                                block,
                                follow.id | FOLLOWING,
                                westplay_shared::RouteAction::Follow,
                                end,
                                &[],
                                Instant::now(),
                            );
                        }
                        let _ = webview.post_json(&followed_message(follow.id, false, "ownWay"));
                        following = None;
                    }
                    step => {
                        match step {
                            handover::Step::Hold { parts, via } => {
                                // Where the game leaves the route picked, and where the waypoint holds it: a route
                                // of ours the game won't take is looked into from these (owner 2026-10-21).
                                let at = |index: usize| follow.positions.get(index).copied().unwrap_or_default();
                                let (left, held) = (at(parts), at(via));
                                log!(
                                    "route handed over: the game leaves the route picked at node {:x} ({:.0}, {:.0}); waypoint at node {:x} ({:.0}, {:.0}), {} in all",
                                    picked[parts],
                                    left[0],
                                    left[1],
                                    picked[via],
                                    held[0],
                                    held[1],
                                    follow.handover.handed().len()
                                );
                            }
                            handover::Step::TryWithout(via) => {
                                log!(
                                    "route handed over: the game follows it; trying without the waypoint at node {via:x}"
                                );
                            }
                            handover::Step::PutBack => {
                                log!(
                                    "route handed over: that waypoint is needed; the ones that held the game handed back"
                                )
                            }
                            handover::Step::Follows | handover::Step::GivesUp => {}
                        }
                        let vias = follow.handover.handed();
                        let _ = route_changes.ask(
                            block,
                            follow.id | FOLLOWING,
                            westplay_shared::RouteAction::Follow,
                            end,
                            vias,
                            Instant::now(),
                        );
                        follow.answered = None;
                    }
                }
            } else if since.elapsed() >= Duration::from_secs(6) {
                // The game took it, but its route can't be read in a game run as administrator: said so.
                let answer = if game_elevated { "elevated" } else { "noAnswer" };
                let _ = webview.post_json(&followed_message(follow.id, false, answer));
                following = None;
            }
        }

        // How Bilibili's player plays, for the page (the YouTube app's own page draws it); its
        // WebView failing closes it (the page opens it again).
        if let Some(player) = &bilibili {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[bilibili] closed with the game");
                } else {
                    log!("[bilibili] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = bilibili_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = bilibili.take() {
                    failed.close(&stage);
                }
                bilibili_message = None;
                bilibili_account_message = None;
                bilibili_confirming = false;
                if bilibili_window_open {
                    bilibili_window_open = false;
                    let _ = webview.post_json(&bilibili::sign_in_message(false));
                }
                let _ = webview.post_json(&bilibili::state_message(None));
            } else {
                let mut state = None;
                for report in player.take_reports() {
                    match report {
                        bilibili::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        bilibili::Report::Answer(answer) => {
                            let _ = webview.post_json(&bilibili::answer_message(&answer));
                        }
                        bilibili::Report::Account(account) => {
                            let message = bilibili::account_message(&account);
                            let _ = webview.post_json(&message);
                            bilibili_account_message = Some(message);
                            // The companion's accounts page shows what this says, and Bilibili's
                            // own client is the one that knows: its page has the session.
                            web_logins.tell_signed_in(weblogin::Site::Bilibili, account.signed_in);
                        }
                        bilibili::Report::SignInWindow(open) => {
                            let _ = webview.post_json(&bilibili::sign_in_message(open));
                            bilibili_window_open = open;
                        }
                        bilibili::Report::Confirming(confirming) => {
                            bilibili_confirming = confirming;
                        }
                        bilibili::Report::State(latest) => {
                            let heard = bilibili_heard(&latest);
                            let loading = heard.doing == play_log::Doing::Loading;
                            if let Some(line) = bilibili_log.heard(Some(heard)) {
                                log!("{line}");
                            }
                            if bilibili_stuck.heard(latest.video.as_deref(), loading, Instant::now()) {
                                let video = latest.video.as_deref().unwrap_or("?");
                                log!(
                                    "[bilibili] {video} still loading after {} s",
                                    play_log::STUCK_AFTER.as_secs()
                                );
                            }
                            if bilibili_was_playing && latest.state == 3 {
                                let video = latest.video.as_deref().unwrap_or("?");
                                log!("[bilibili] {video} stopped to buffer at {:.1} s", latest.time);
                            }
                            bilibili_was_playing = latest.state == 1;
                            state = Some(latest);
                        }
                    }
                }
                if let Some(state) = state {
                    let message = bilibili::state_message(Some(&state));
                    let _ = webview.post_json(&message);
                    bilibili_message = Some(message);
                }
            }
        }


        // How YouTube's player plays, for the page; its WebView failing closes it (the page opens it again).
        if let Some(player) = &youtube {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[youtube] closed with the game");
                } else {
                    log!("[youtube] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = youtube_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = youtube.take() {
                    failed.close(&stage);
                }
                youtube_message = None;
                youtube_account_message = None;
                youtube_confirming = false;
                if youtube_window_open {
                    youtube_window_open = false;
                    let _ = webview.post_json(&youtube::sign_in_message(false));
                }
                let _ = webview.post_json(&youtube::state_message(None));
            } else {
                // Every answer, and how the player plays now.
                let mut state = None;
                for report in player.take_reports() {
                    match report {
                        youtube::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        youtube::Report::Answer(answer) => {
                            let _ = webview.post_json(&youtube::answer_message(&answer));
                        }
                        youtube::Report::Account(account) => {
                            let message = youtube::account_message(&account);
                            let _ = webview.post_json(&message);
                            youtube_account_message = Some(message);
                            if status.youtube_signed_in != Some(account.signed_in) {
                                status.youtube_signed_in = Some(account.signed_in);
                                (config.on_status)(&status);
                            }
                        }
                        youtube::Report::SignInWindow(open) => {
                            let _ = webview.post_json(&youtube::sign_in_message(open));
                            youtube_window_open = open;
                        }
                        youtube::Report::Confirming(confirming) => {
                            // Signed in in YouTube's window: YouTube Music (the same sign-in) loads again too.
                            if confirming && let Some(music) = &youtube_music {
                                let _ = music.reload();
                            }
                            youtube_confirming = confirming;
                        }
                        youtube::Report::State(latest) => {
                            let heard = youtube_heard(&latest);
                            let loading = heard.doing == play_log::Doing::Loading;
                            if let Some(line) = youtube_log.heard(Some(heard)) {
                                log!("{line}");
                            }
                            // Still loading a while after it began: why not yet, as the page reads it.
                            if youtube_stuck.heard(latest.video.as_deref(), loading, Instant::now()) {
                                let video = latest.video.as_deref().unwrap_or("?");
                                let why =
                                    latest.diag.as_ref().map_or("nothing read".to_owned(), |diag| diag.to_string());
                                log!(
                                    "[youtube] {video} still loading after {} s: {why}",
                                    play_log::STUCK_AFTER.as_secs()
                                );
                            }
                            if youtube_was_playing && latest.state == 3 {
                                let video = latest.video.as_deref().unwrap_or("?");
                                log!("[youtube] {video} stopped to buffer at {:.1} s", latest.time);
                            }
                            youtube_was_playing = latest.state == 1;
                            // Playing with its picture not over the whole page (players, 2026-10-27: the next
                            // video small in the top left): what the page has, once a video and look.
                            if let Some(picture) = &latest.picture {
                                let seen = (latest.video.clone(), picture.clone());
                                if youtube_picture.as_ref() != Some(&seen) {
                                    let video = latest.video.as_deref().unwrap_or("?");
                                    log!("[youtube] {video}'s picture isn't over the whole page: {picture}");
                                    youtube_picture = Some(seen);
                                }
                            }
                            state = Some(latest);
                        }
                    }
                }
                if let Some(state) = state {
                    let message = youtube::state_message(Some(&state));
                    let _ = webview.post_json(&message);
                    youtube_message = Some(message);
                }
            }
        }

        // QQ Music's own player: what it says (its state, its answers, what it plays), sent on to the page.
        if qq_music.as_ref().is_some_and(|app| players_closing || app.failed()) {
            if let Some(failed) = qq_music.take() {
                failed.close(&stage);
            }
            qq_music_state = None;
            qq_music_playback = None;
            let _ = webview.post_json(&qq_music::state_message(None));
        }
        if let Some(app) = &qq_music {
            for report in app.take_reports() {
                match report {
                    qq_music::Report::State(state) => {
                        let message = qq_music::state_message(Some(&state));
                        let _ = webview.post_json(&message);
                        qq_music_state = Some(message);
                    }
                    qq_music::Report::Answer(answer) => {
                        // What came back, and why if it couldn't: the page's own console isn't in this
                        // log, so a question that never comes back otherwise only shows as a spinner in
                        // the cab with nothing said of it here.
                        let what = if answer.failed {
                            format!("failed: {}", answer.why.as_deref().unwrap_or("the page gave no reason"))
                        } else {
                            [
                                (answer.home.is_some(), "home"),
                                (answer.top.is_some(), "top"),
                                (answer.search.is_some(), "search"),
                                (answer.collection.is_some(), "collection"),
                                (answer.lyrics.is_some(), "lyrics"),
                            ]
                            .into_iter()
                            .filter(|(there, _)| *there)
                            .map(|(_, name)| name)
                            .collect::<Vec<_>>()
                            .join("+")
                        };
                        log!("[qq music] answered {}: {what}", answer.answer);
                        let _ = webview.post_json(&qq_music::answer_message(&answer));
                    }
                    qq_music::Report::Playback(playback) => {
                        let message = qq_music::playback_message(playback.as_deref());
                        let _ = webview.post_json(&message);
                        qq_music_playback = Some(message);
                    }
                }
            }
        }

        // The web app's page: its own title (for the bar above it), and the field of its page the player's
        // own keyboard types into. Its WebView failing closes it (the page opens it again).
        if let Some(app) = &webapp {
            // The player's own zoom (the right Ctrl with the wheel) catching up with the wheel: smoothly, every turn
            // (webapp.rs `tick`, which is what makes it stepless).
            app.tick(Instant::now());
            if app.failed() || players_closing {
                if players_closing {
                    log!("[{}] closed with the game", app.site().log_name());
                } else {
                    log!("[{}] its browser failed: closed, the page opens it again", app.site().log_name());
                }
                if let Some(failed) = webapp.take() {
                    failed.close(&stage);
                }
                webapp_message = None;
                webapp_selected = 0;
                webapp_song = None;
                bridge.bridge().typing.selection.store(0, Ordering::Release);
                let _ = webview.post_json(&webapp::state_message(None));
                let _ = webview.post_json(&webapp::media_message(None));
                let _ = webview.post_json(&webapp::lyrics_message(None));
            } else {
                let mut titled = false;
        for report in app.take_reports() {
                    match report {
                        webapp::Report::State => titled = true,
                        webapp::Report::Media(media) => {
                            // The dashboard's Now Playing shows what the site plays as it shows WestPlay's own
                            // players: its song, its cover, its line of words. The song is said once (its words'
                            // line changing every few seconds isn't news).
                            let song = media.as_ref().map(|media| {
                                format!("{}|{}|{}", media.title, media.artist, media.playing)
                            });
                            if song != webapp_song {
                                match &media {
                                    Some(media) => {
                                        let cover = media.artwork.as_deref().map(|url| &url[url.len().saturating_sub(40)..]);
                                        log!(
                                            "[{}] playing: {} — {} · cover {}",
                                            app.site().log_name(),
                                            media.title,
                                            media.artist,
                                            cover.unwrap_or("none"),
                                        )
                                    }
                                    None => log!("[{}] nothing playing", app.site().log_name()),
                                }
                                webapp_song = song;
                            }
                            let _ = webview.post_json(&webapp::media_message(media.as_ref()));
                        }
                        webapp::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        webapp::Report::Lyrics(lyrics) => {
                            match &lyrics {
                                Some(lyrics) => {
                                    log!("[{}] its words: {} lines", app.site().log_name(), lyrics.lines.len())
                                }
                                None => log!("[{}] no words for what it plays", app.site().log_name()),
                            }
                            let _ = webview.post_json(&webapp::lyrics_message(lyrics.as_ref()));
                        }
                        webapp::Report::LyricAt(at) => {
                            let _ = webview.post_json(&webapp::lyric_at_message(at));
                        }
                        webapp::Report::Volume(level) => {
                            let _ = webview.post_json(&webapp::volume_message(level));
                        }
                        webapp::Report::Typing { on, text } => {
                            // The game's keys go into the page's field while one has the focus (the cabin
                            // page's own fields are elsewhere: the site has the whole window), and the cabin's
                            // keyboard comes up for it too, typing there through the host.
                            if on {
                                webapp_typed = webapp_typed.wrapping_add(1).max(1);
                                webapp_selected = webapp_typed;
                            } else {
                                webapp_selected = 0;
                            }
                            bridge.bridge().typing.selection.store(webapp_selected, Ordering::Release);
                            let message = webapp::typing_message(on, &text, webapp_selected);
                            let _ = webview.post_json(&message);
                        }
                    }
                }
                if titled {
                    let message = webapp::state_message(Some(&app.state()));
                    let _ = webview.post_json(&message);
                    webapp_message = Some(message);
                }
            }
        }

        // What Spotify's page says (signed in, playing) and its sign-in window, for the page; its WebView
        // failing closes it (the page opens it again).
        if let Some(player) = &spotify {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[spotify] closed with the game");
                } else {
                    log!("[spotify] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = spotify_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = spotify.take() {
                    failed.close(&stage);
                }
                spotify_state = None;
                spotify_playback = None;
                status.spotify_signed_in = None;
                status.spotify_signing_in = false;
                spotify_signing_in = false;
                spotify_confirming = false;
                (config.on_status)(&status);
                let _ = webview.post_json(&spotify::state_message(None, false));
                let _ = webview.post_json(&spotify::playback_message(None));
            } else {
                let mut state_changed = false;
                for report in player.take_reports() {
                    match report {
                        spotify::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        spotify::Report::State(state) => {
                            if status.spotify_signed_in != Some(state.signed_in) {
                                status.spotify_signed_in = Some(state.signed_in);
                                (config.on_status)(&status);
                            }
                            spotify_state = Some(state);
                            state_changed = true;
                        }
                        spotify::Report::SignInWindow(open) => {
                            spotify_signing_in = open;
                            status.spotify_signing_in = spotify_signing_in || spotify_confirming;
                            (config.on_status)(&status);
                            state_changed = true;
                        }
                        spotify::Report::Confirming(confirming) => {
                            spotify_confirming = confirming;
                            status.spotify_signing_in = spotify_signing_in || spotify_confirming;
                            (config.on_status)(&status);
                        }
                        // Answers and what plays go straight on to the page (never logged).
                        spotify::Report::Answer(answer) => {
                            let _ = webview.post_json(&spotify::answer_message(&answer));
                        }
                        spotify::Report::Timing(timing) => log!("{}", timing.line()),
                        spotify::Report::Playback(playback) => {
                            // What plays on the account's other devices (a phone) isn't this player's.
                            let here = playback.as_deref().filter(|playback| playback.here != Some(false));
                            let heard = here.map(|playback| play_log::Heard {
                                doing: if playback.playing {
                                    play_log::Doing::Playing
                                } else {
                                    play_log::Doing::Paused
                                },
                                track: playback.track.as_ref().map(|track| track.uri.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = spotify_log.heard(heard) {
                                log!("{line}");
                            }
                            let message = spotify::playback_message(playback.as_deref());
                            let _ = webview.post_json(&message);
                            spotify_playback = Some(message);
                        }
                    }
                }
                if state_changed {
                    let _ = webview.post_json(&spotify::state_message(spotify_state.as_ref(), spotify_signing_in));
                }
            }
        }

        // What Apple Music's page says, and its sign-in window, for the page; its WebView failing closes it.
        if let Some(player) = &apple_music {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[apple music] closed with the game");
                } else {
                    log!("[apple music] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = apple_music_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = apple_music.take() {
                    failed.close(&stage);
                }
                apple_music_state = None;
                apple_music_playback = None;
                (apple_music_window_open, apple_music_confirming) = (false, false);
                status.apple_music_signed_in = None;
                status.apple_music_signing_in = false;
                (config.on_status)(&status);
                let _ = webview.post_json(&apple_music::state_message(None, false));
                let _ = webview.post_json(&apple_music::playback_message(None));
            } else {
                let mut state_changed = false;
                for report in player.take_reports() {
                    match report {
                        apple_music::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        apple_music::Report::State(state) => {
                            if status.apple_music_signed_in != Some(state.signed_in) {
                                status.apple_music_signed_in = Some(state.signed_in);
                                (config.on_status)(&status);
                            }
                            apple_music_state = Some(state);
                            state_changed = true;
                        }
                        apple_music::Report::SignInWindow(open) => {
                            apple_music_window_open = open;
                            state_changed = true;
                        }
                        // The cab shows it signing in until the page here says it's signed in (not signed out
                        // for a moment as it loads again).
                        apple_music::Report::Confirming(confirming) => {
                            apple_music_confirming = confirming;
                            state_changed = true;
                        }
                        // Answers and what plays go straight on to the page (never logged).
                        apple_music::Report::Answer(answer) => {
                            let _ = webview.post_json(&apple_music::answer_message(&answer));
                        }
                        // Times only (never what played): for the log.
                        apple_music::Report::Timing(timing) => log!("{}", timing.line()),
                        apple_music::Report::Playback(playback) => {
                            let heard = playback.as_deref().map(|playback| play_log::Heard {
                                doing: play_log::doing(playback.loading, playback.playing),
                                track: playback.track.as_ref().map(|track| track.id.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = apple_music_log.heard(heard) {
                                log!("{line}");
                            }
                            let message = apple_music::playback_message(playback.as_deref());
                            let _ = webview.post_json(&message);
                            apple_music_playback = Some(message);
                        }
                    }
                }
                if state_changed {
                    let signing_in = apple_music_window_open || apple_music_confirming;
                    if status.apple_music_signing_in != signing_in {
                        status.apple_music_signing_in = signing_in;
                        (config.on_status)(&status);
                    }
                    let message = apple_music::state_message(apple_music_state.as_ref(), signing_in);
                    let _ = webview.post_json(&message);
                }
            }
        }

        // What Player's page says, for the page; its WebView failing closes it, as the game closing does.
        if let Some(player) = &music_player {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[player] closed with the game");
                } else {
                    log!("[player] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = music_player_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = music_player.take() {
                    failed.close(&stage);
                }
                music_player_playback = None;
                let _ = webview.post_json(&music_folder::playback_message(None));
            } else {
                for report in player.take_reports() {
                    match report {
                        music_folder::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        music_folder::Report::Playback(playback) => {
                            // Times only in the log, never the song.
                            let heard = playback.as_deref().map(|playback| play_log::Heard {
                                doing: play_log::doing(playback.loading, playback.playing),
                                track: Some(playback.file.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = music_player_log.heard(heard) {
                                log!("{line}");
                            }
                            let message = music_folder::playback_message(playback.as_deref());
                            let _ = webview.post_json(&message);
                            music_player_playback = Some(message);
                        }
                    }
                }
            }
        }

        // What Radio's page says, for the page; its WebView failing closes it, as the game closing does.
        if let Some(player) = &radio {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[radio] closed with the game");
                } else {
                    log!("[radio] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = radio_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = radio.take() {
                    failed.close(&stage);
                }
                radio_playback = None;
                let _ = webview.post_json(&radio::playback_message(None));
            } else {
                for report in player.take_reports() {
                    match report {
                        radio::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        radio::Report::Answer(answer) => {
                            let _ = webview.post_json(&radio::answer_message(&answer));
                        }
                        radio::Report::Playback(playback) => {
                            let heard = playback.as_ref().map(|playback| play_log::Heard {
                                doing: match playback.status.as_str() {
                                    "playing" => play_log::Doing::Playing,
                                    "loading" => play_log::Doing::Loading,
                                    _ => play_log::Doing::Paused,
                                },
                                track: Some(playback.title.as_str()),
                                position: 0.0,
                            });
                            if let Some(line) = radio_log.heard(heard) {
                                log!("{line}");
                            }
                            let message = radio::playback_message(playback.as_ref());
                            let _ = webview.post_json(&message);
                            radio_playback = Some(message);
                        }
                    }
                }
            }
        }

        // What Safari's pages say, for the page; its browser failing closes it, as the game closing does (every tab
        // let go: the page shows them again as it wants them).
        if let Some(browser) = &mut safari {
            for report in browser.take_reports(&stage) {
                let message = report.message();
                match &report {
                    safari::Report::Tab { tab, .. } => {
                        safari_tabs.insert(*tab, message.clone());
                    }
                    safari::Report::Closed { tab } | safari::Report::LetGo { tab } => {
                        safari_tabs.remove(tab);
                    }
                    safari::Report::Playing(playing) => safari_playing = *playing,
                    _ => {}
                }
                let _ = webview.post_json(&message);
            }
            if browser.failed() || players_closing {
                if players_closing {
                    log!("[safari] closed with the game");
                } else {
                    log!("[safari] its browser failed: closed, the page opens it again");
                }
                for tab in browser.live() {
                    let _ = webview.post_json(&safari::Report::LetGo { tab }.message());
                }
                if let Some(gone) = safari.take() {
                    gone.close(&stage);
                }
                safari_tabs.clear();
                if safari_playing {
                    safari_playing = false;
                    let _ = webview.post_json(&safari::Report::Playing(false).message());
                }
            }
        }

        // What YouTube Music's page says, and its sign-in window, for the page; its WebView failing closes it.
        if let Some(player) = &youtube_music {
            if player.failed() || players_closing {
                if players_closing {
                    log!("[youtube music] closed with the game");
                } else {
                    log!("[youtube music] its browser failed: closed, the page opens it again");
                }
                if let Some(line) = youtube_music_log.heard(None) {
                    log!("{line}");
                }
                if let Some(failed) = youtube_music.take() {
                    failed.close(&stage);
                }
                youtube_music_state = None;
                youtube_music_playback = None;
                (youtube_music_window_open, youtube_music_confirming) = (false, false);
                let _ = webview.post_json(&youtube_music::state_message(None, false));
                let _ = webview.post_json(&youtube_music::playback_message(None));
            } else {
                let mut state_changed = false;
                for report in player.take_reports() {
                    match report {
                        youtube_music::Report::Spectrum(bars) => {
                            let _ = webview.post_json(&speakers::spectrum_message(&bars));
                        }
                        youtube_music::Report::State(state) => {
                            // One sign-in for both: the companion hears it as YouTube's.
                            if status.youtube_signed_in != Some(state.signed_in) {
                                status.youtube_signed_in = Some(state.signed_in);
                                (config.on_status)(&status);
                            }
                            youtube_music_state = Some(state);
                            state_changed = true;
                        }
                        youtube_music::Report::SignInWindow(open) => {
                            youtube_music_window_open = open;
                            state_changed = true;
                        }
                        // The cab shows it signing in until the page here says it's signed in; YouTube (the same
                        // sign-in) loads again too.
                        youtube_music::Report::Confirming(confirming) => {
                            if confirming && let Some(youtube) = &youtube {
                                let _ = youtube.reload();
                            }
                            youtube_music_confirming = confirming;
                            state_changed = true;
                        }
                        // Answers and what plays go straight on to the page (never logged).
                        youtube_music::Report::Answer(answer) => {
                            let _ = webview.post_json(&youtube_music::answer_message(&answer));
                        }
                        // Times only (never what played): for the log.
                        youtube_music::Report::Timing(timing) => log!("{}", timing.line()),
                        youtube_music::Report::Playback(playback) => {
                            let heard = playback.as_deref().map(|playback| play_log::Heard {
                                doing: play_log::doing(playback.loading, playback.playing),
                                track: Some(playback.track.video.as_str()),
                                position: playback.position,
                            });
                            if let Some(line) = youtube_music_log.heard(heard) {
                                log!("{line}");
                            }
                            let message = youtube_music::playback_message(playback.as_deref());
                            let _ = webview.post_json(&message);
                            youtube_music_playback = Some(message);
                        }
                    }
                }
                if state_changed {
                    let signing_in = youtube_music_window_open || youtube_music_confirming;
                    let message = youtube_music::state_message(youtube_music_state.as_ref(), signing_in);
                    let _ = webview.post_json(&message);
                }
            }
        }

        // Both YouTube players share the same account in the companion. Closing either
        // WebView must also release its pending sign-in, even if no final report arrived.
        let signing_in = youtube_window_open || youtube_confirming || youtube_music_window_open || youtube_music_confirming;
        if status.youtube_signing_in != signing_in {
            status.youtube_signing_in = signing_in;
            (config.on_status)(&status);
        }

        // What the player typed on their own keyboard, and whether it types (the plugin decides: the truck
        // standing still, a field selected then).
        let typing_block = &bridge.bridge().typing;
        let typed: Vec<u32> = std::iter::from_fn(|| typing_block.keys.pop()).collect();
        if let Some(message) = typing::typed_message(&typed, typing::clipboard_text) {
            let _ = webview.post_json(&message);
            // The site's own field, while the player's keyboard types into it (the web app) — unless the cabin's own
            // input method is reading those keys for it (`PageMessage::Ime`), in which case what it commits
            // goes over whole (`webAppText`, as the cabin keyboard's own keys do).
            if webapp_selected != 0
                && typing_block.selection.load(Ordering::Acquire) == webapp_selected
                && !ime_takes_keys
                && let Some(app) = &webapp
            {
                let _ = app.type_message(&message);
            }
        }
        let state = westplay_shared::TypingState::from_code(typing_block.state.load(Ordering::Acquire));
        if typing_state != Some(state) {
            typing_state = Some(state);
            let _ = webview.post_json(&typing::state_message(state));
        }

        // YouTube's, Apple Music's, YouTube Music's and Spotify's sound from the truck's own speakers, heard from the
        // driver's head (as last told, every 50 ms); muffled with the camera outside the cab, seen on every pass (as
        // quick as the game's cut).
        if let (Some(truck), Some(telemetry)) = (&last_truck, &last_telemetry) {
            let plugin = &bridge.bridge().plugin;
            // The cab drawn: WestPlay's screen, or the cab's mark (the tablet's left out as the player looks away).
            let cab_drawn = camera::drawn_frame(
                plugin.screen_frame.load(Ordering::Acquire),
                plugin.cab_frame.load(Ordering::Acquire),
            );
            let game_frame = plugin.heartbeat.load(Ordering::Acquire);
            let (electrics, paused) = (telemetry.electric_enabled, telemetry.paused);
            // The camera's own distance from the seat, first: "out of the cab" is that (`camera.rs`
            // `OUTSIDE_METRES`), the screen's drawing only the answer when the game won't say where
            // its camera is — the third-person one often still draws WestPlay's screen, and the sound
            // never went dull (owner 2026-11-19).
            let outside = camera.outside(
                truck.id.as_str(),
                cab_drawn,
                game_frame,
                electrics,
                paused,
            );
            if outside != was_outside {
                was_outside = outside;
                log!("camera: {} the cab", if outside { "outside" } else { "in" });
            }
            // The game's menu gone while it's still paused: the music back as its still picture shows.
            let gone = menu.update(paused, camera::drawn(cab_drawn, game_frame), outside);
            if gone != menu_gone {
                menu_gone = gone;
                if gone {
                    log!("the game's menu has gone, the game about to run again");
                }
                let _ = webview.post_json(&serde_json::json!({ "type": "menuGone", "gone": gone }).to_string());
            }
            let distance = camera::Camera::distance(telemetry, outside).unwrap_or(0.0) as f32;
            let turn = game_settings.camera().steering_turn(telemetry.steering);
            let head = speakers::Head::of(telemetry).turned(turn);
            // The truck's speakers: its parts' for a truck whose speakers come with them (none until they're
            // found), else its own. Switched off in the cab's Settings › Sound, no speakers at all — the sound
            // plays as it is (stereo), through the tone and the cab's walls alone, the way a truck WestPlay has
            // no speakers for plays (FIXES §72).
            let truck_speakers = if spatial {
                match (&coach_sets, &part_speakers) {
                    // A coach's: the driver's pair or its passengers', as the companion's setting says
                    // (owner 2026-11-13: a coach has a cockpit system and a passengers' one).
                    (Some((driver, passengers)), _) => Some(match config.settings.get().sound.coach {
                        settings::CoachSpeakers::Driver => driver.as_slice(),
                        settings::CoachSpeakers::Passengers => passengers.as_slice(),
                    }),
                    (None, Some(found)) if found.truck == *truck => found.speakers.as_deref(),
                    _ if speakers::by_parts(truck.id.as_str()) => None,
                    _ => speakers::in_truck_named(truck.id.as_str(), truck.name.as_str()),
                }
            } else {
                None
            };
            if let Some(player) = &youtube {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(player) = &apple_music {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(player) = &youtube_music {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(player) = &spotify {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(player) = &qq_music {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            // Bilibili's own client (bilibili.rs), the same way: its page plays the video's sound,
            // and this is what places it at the truck's speakers rather than in front of the face.
            // Its `Command::Speakers` / `Head` / `Outside` / `Tone` were wired and tested but never
            // sent — this list is where every player is told, and it was missing here.
            if let Some(player) = &bilibili {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            // The web app's site (NetEase Cloud Music, Bilibili): its sound through the
            // truck's own speakers too, where the page's stream is one the browser lets out that way (webapp.rs).
            if let Some(player) = &webapp {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(player) = &music_player {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(player) = &radio {
                let _ = player.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            if let Some(browser) = &mut safari {
                browser.cab(truck_speakers, head, outside, distance, equalizer, spectrum);
            }
            // The cab's own page too: NetEase Cloud Music's app plays through the page's own element, so its
            // sound is placed here, told the same speakers, head, camera and tone as the music pages are —
            // only as one of them changes, since this loop runs every game frame and the page needn't hear
            // that often.
            let cab_now = (truck_speakers.map(<[speakers::Speaker]>::to_vec), head, outside, distance, equalizer);
            if cab_told.as_ref() != Some(&cab_now) {
                cab_told = Some(cab_now);
                // `webview` is the cabin page itself: its own player (NetEase Cloud Music's app draws itself
                // there) places its sound through the truck's speakers from this same message — the music
                // pages get theirs from `cab_sound.js` over their own ones.
                let _ = webview.post_json(&speakers::cab_message(
                    truck_speakers,
                    head,
                    outside,
                    distance,
                    equalizer,
                ));
            }
        }

        // TruckersMP's players around the player, as the plugin last wrote them: to the page as they change (each
        // game frame's), at most 30 times a second; none when the game isn't under TruckersMP.
        if last_nearby_post.elapsed() >= NEARBY_POST_EVERY {
            last_nearby_post = Instant::now();
            let nearby = if truckersmp { bridge.bridge().plugin.nearby.read() } else { None };
            let frame = nearby.as_ref().map(|nearby| nearby.frame).filter(|&frame| frame != 0);
            if frame != nearby_sent {
                nearby_sent = frame;
                let _ = webview.post_json(&nearby_message(nearby.as_ref().filter(|_| frame.is_some())));
            }
        }

        if last_telemetry_post.elapsed() >= Duration::from_millis(50) {
            last_telemetry_post = Instant::now();
            // The game's fatigue simulation, read from its own config: with it off there's no forced rest, so
            // the map's countdown goes away (FIXES §69).
            let fatigue = game_settings.fatigue();
            if fatigue_sent != Some(fatigue) {
                fatigue_sent = Some(fatigue);
                let message = serde_json::json!({ "type": "fatigue", "on": fatigue });
                let _ = webview.post_json(&message.to_string());
            }
            let plugin = &bridge.bridge().plugin;
            // The traffic light ahead: the worker reads the game's semaphores from where the truck is; the
            // page is told when it changes (its state or countdown).
            if game_running {
                if let Some(telemetry) = last_telemetry {
                    traffic_lights.set_pose(telemetry.x as f32, telemetry.z as f32, telemetry.heading as f32);
                } else {
                    traffic_lights.clear_pose();
                }
            } else {
                traffic_lights.clear_pose();
            }
            let light = traffic_lights.latest();
            if light != last_traffic_light {
                last_traffic_light = light.clone();
                let _ = webview.post_json(&traffic_lights::message(light.as_ref()));
            }
            if let Some(truck) = plugin.truck.read()
                && last_truck != Some(truck)
            {
                if truck != TruckInfo::default() {
                    startup::mark("host: truck sent to the page");
                }
                last_truck = Some(truck);
                // A bus's Gps part: its glass is the truck's (the layout the same).
                if let Some(layout) = last_layout {
                    place_page(layout, last_truck.as_ref(), &mut page_place, &stage, &webview, &mut pointer);
                }
                coach_sets = speakers::coach(truck.id.as_str(), truck.axles).map(|coach| {
                    let sets = (coach.driver_speakers(truck.head), coach.passenger_speakers(truck.head));
                    log!(
                        "speakers: {} ({}), {} axles: coach {}, the driver's {}, the passengers' {}",
                        truck.id.as_str(),
                        truck.plate.as_str(),
                        truck.axles,
                        coach.interior,
                        sets.0.len(),
                        sets.1.len()
                    );
                    sets
                });
                if coach_sets.is_none() && speakers::is_coach(truck.id.as_str()) {
                    let (id, plate) = (truck.id.as_str(), truck.plate.as_str());
                    log!("speakers: {id} ({plate}): no coach body on {} axles", truck.axles);
                }
                player_watch.truck(truck);
                let changed = vehicle_changed(&mut last_vehicle, truck);
                if changed {
                    welcome = NativeWelcome::default();
                    waiting_for_welcome = false;
                }
                let message = serde_json::json!({ "type": "truck", "data": truck, "vehicleChanged": changed });
                let _ = webview.post_json(&message.to_string());
            }
            if let Some(job) = plugin.job.read()
                && last_job != Some(job)
            {
                last_job = Some(job);
                let message = serde_json::json!({ "type": "job", "data": job });
                let _ = webview.post_json(&message.to_string());
            }
            // The passenger job's leg: the game's `bus_job`, stage 0 of N until the coach has made all its stops.
            if let Some(coach) = plugin.coach_job.read()
                && (last_coach != Some(coach) || last_bus != bus_schedule)
            {
                last_coach = Some(coach);
                last_bus = bus_schedule.clone();
                let message = serde_json::json!({
                    "type": "coach",
                    "data": coach,
                    "schedule": bus_schedule.as_ref().map(|bus| {
                        // The game's own name for a stop, else the token's last part (`chzurichw`).
                        let name = |stop: &str| -> String {
                            stop_names
                                .as_deref()
                                .and_then(|names| names.stop(stop))
                                .map_or_else(|| stop.rsplit('.').next().unwrap_or(stop).to_owned(), str::to_owned)
                        };
                        serde_json::json!({
                            "stage": bus.stage,
                            "stages": bus.stages.iter().map(|stage| serde_json::json!({
                                "source": stage.source,
                                "sourceName": name(&stage.source),
                                "target": stage.target,
                                "targetName": name(&stage.target),
                                "distance": stage.distance,
                                "travelled": stage.travelled,
                                "stageTime": stage.stage_time,
                                "due": stage.due(),
                            })).collect::<Vec<_>>(),
                        })
                    }),
                });
                let _ = webview.post_json(&message.to_string());
            }
            // The trailer hitched (empty fields when there is none): the app shows its wear and its cargo's
            // damage from the telemetry; which trailer it is comes from here.
            if let Some(trailer) = plugin.trailer.read()
                && last_trailer != Some(trailer)
            {
                last_trailer = Some(trailer);
                let message = serde_json::json!({ "type": "trailer", "data": trailer });
                let _ = webview.post_json(&message.to_string());
            }
            let game = westplay_setup::game::Kind::of_bridge(plugin.game.load(Ordering::Acquire));
            let current_profile = game.is_some() && game == receiver_game;
            let truck = last_truck.unwrap_or_default();
            let registration = (current_profile, truck.id);
            if registered_truck != Some(registration) {
                let registry = if current_profile {
                    receiver_registry(&truck, &receivers, &bundled)
                } else {
                    westplay_shared::receiver::Registry::new(Default::default(), false)
                };
                host.receivers.write(&registry);
                registered_truck = Some(registration);
            }
            let mut layout = plugin.screen_layout.load(Ordering::Acquire);
            // Reject a stale vehicle layout while the declaration takes effect.
            // A fitted tablet remains valid when it is the only available screen.
            let id = truck.id.as_str();
            if current_profile && receivers.contains_key(id.strip_prefix("vehicle.").unwrap_or(id))
                && !matches!(layout_name(layout), Some("adaptive" | "tablet" | "gps-compat"))
            {
                layout = 0;
            }
            if last_layout != Some(layout) {
                last_layout = Some(layout);
                // The page in the shape the game shows it in on this screen (none drawn yet: as it was), before
                // the page hears of the screen and lays itself out for it.
                place_page(layout, last_truck.as_ref(), &mut page_place, &stage, &webview, &mut pointer);
                let _ = webview.post_json(&screen_message(layout, &bundled));
            }
            // Let the page see this tick's vehicle and screen before its power edge.
            // A game that closed leaves its last telemetry behind: do not power on a reloaded page.
            if game_running
                && let Some(telemetry) = plugin.telemetry.read()
                && (!telemetry.electric_enabled || current_profile)
            {
                let delay = last_vehicle.as_ref().and_then(|v| {
                    let id = v.id.as_str();
                    receivers.get(id.strip_prefix("vehicle.").unwrap_or(id))
                }).map_or(0, |receiver| receiver.startup_delay_ms);
                let waiting = welcome.waiting(delay, &telemetry, Instant::now());
                if last_telemetry != Some(telemetry) || waiting != waiting_for_welcome {
                    last_telemetry = Some(telemetry);
                    waiting_for_welcome = waiting;
                    // Keep the actual telemetry for audio and camera tracking. The cabin's
                    // own intro only starts when it can be seen on the vehicle.
                    let page = Telemetry { electric_enabled: telemetry.electric_enabled && !waiting, ..telemetry };
                    let message = serde_json::json!({ "type": "telemetry", "data": page });
                    let _ = webview.post_json(&message.to_string());
                }
            }
        }

        std::thread::sleep(Duration::from_millis(1));
    }

    host.frame_generation.store(0, Ordering::Release);
    host.screen_enabled.store(0, Ordering::Release);
    host.cluster_enabled.store(0, Ordering::Release);
    host.pid.store(0, Ordering::Release);
    drop(pipeline);
    if browser_gone {
        return Err(Box::new(BrowserGone));
    }
    if gpu_changed {
        return Err(Box::new(graphics::GpuChanged));
    }
    Ok(())
}

/// Whether the game's plugin is alive, judged by its heartbeat (its frame count) having moved within
/// [`GAME_TIMEOUT`]. The first value seen proves nothing: a game that's gone may have left it.
#[derive(Default)]
struct Liveness {
    last: Option<(u64, Instant)>,
}

/// A game whose heartbeat stands still this long is taken to be gone (crashed, or stopped responding).
const GAME_TIMEOUT: Duration = Duration::from_secs(3);

impl Liveness {
    fn update(&mut self, heartbeat: u64, now: Instant) -> bool {
        match self.last {
            Some((seen, _)) if seen == heartbeat => {}
            Some(_) => self.last = Some((heartbeat, now)),
            None => self.last = Some((heartbeat, now.checked_sub(GAME_TIMEOUT).unwrap_or(now))),
        }
        self.last.is_some_and(|(_, moved)| now.duration_since(moved) < GAME_TIMEOUT)
    }
}

/// Being the one WestPlay running in this Windows session: two would both drive the game's bridge (taking
/// turns at its typed-key queue, which has room for one reader, and flipping the game between their frames).
/// Held for as long as the app runs; a WestPlay that's killed lets go with its process.
pub struct Instance(windows::Win32::Foundation::HANDLE);

// SAFETY: a handle to a named mutex, only ever closed (once, as it goes), from whichever thread.
unsafe impl Send for Instance {}

impl Instance {
    /// Claims being the one WestPlay, or `None` if another is running.
    pub fn claim() -> Option<Self> {
        Self::claim_named(windows::core::w!(r"Local\WestPlay.Instance"))
    }

    fn claim_named(name: windows::core::PCWSTR) -> Option<Self> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        // SAFETY: a plain call: the name is a static string, the mutex is the process's own.
        let handle = unsafe { windows::Win32::System::Threading::CreateMutexW(None, false, name) }.ok()?;
        // SAFETY: reads this thread's last error, right after the call it's for.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` was just opened, and nothing else holds it.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }
        Some(Self(handle))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the mutex is this `Instance`'s own, closed once, as it goes.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Tells the player WestPlay is already running (a second one was started), in a message box.
pub fn tell_already_running() {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    // SAFETY: a message box with static strings, no owner window.
    unsafe {
        MessageBoxW(
            None,
            windows::core::w!("WestPlay is already running. Find it in the taskbar or the notification area."),
            windows::core::w!("WestPlay"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// [`run`] stopped because WebView2's browser process exited, taking the cabin page's WebView with it: run it
/// again, on a new thread (the thread's composition, set up for the WebView, can't be set up twice).
#[derive(Debug)]
pub struct BrowserGone;

impl std::fmt::Display for BrowserGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the cabin browser (WebView2) stopped")
    }
}

impl std::error::Error for BrowserGone {}

/// Logs the startup stages the host sees by watching: the game connecting, the first frame captured, the
/// game first drawing one on the truck's screen (its frame counter moving on from `screen_frame_before`).
/// Whether any are still to come.
fn log_startup(bridge: &BridgeMapping, pipeline: Option<&Pipeline>, screen_frame_before: u64) -> bool {
    let plugin = &bridge.bridge().plugin;
    let stages = [
        (plugin.pid.load(Ordering::Relaxed) != 0, "game: connected"),
        (pipeline.is_some_and(|p| p.capture.frames.load(Ordering::Relaxed) > 0), "host: first frame captured"),
        (
            plugin.screen_frame.load(Ordering::Relaxed) != screen_frame_before,
            "game: drawing WestPlay on the truck's screen",
        ),
    ];
    for (reached, stage) in stages {
        if reached {
            startup::mark(stage);
        }
    }
    !stages.iter().all(|(reached, _)| *reached)
}

/// Whether `window` (its handle) is the one in front, as Windows says.
pub fn in_front(window: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: a plain question, with nothing passed.
    unsafe { GetForegroundWindow() }.0 as isize == window
}

/// The `msedgewebview2.exe` processes this one started, at any depth: the pages WebView2 is running
/// for it, by pid. A page that dies (a crash, or STATUS_BREAKPOINT) leaves its process gone; the next
/// one is the page loading again.
///
/// Any depth, because WebView2's tree is a browser process of ours, then the page's renderer under it:
/// the renderer is what a crash takes, and its parent is the browser process, not this one.

/// The WebView2 **browser** processes run under this app (not the renderers).
///
/// `page_processes` collects every `msedgewebview2.exe` in the tree — the cab's page, the
/// companion window, and every player's hidden page (Spotify, YouTube, Apple Music, QQ Music).
/// Renderers come and go all the time: a hidden player's page is closed, a background page is
/// reclaimed. Watching those made `watch_companion` reload the companion window whenever a
/// *player* closed (`owner 2026-11-23`: "the main window keeps refreshing"), because one of the
/// ids it had seen was no longer there.
///
/// This one keeps only the browser processes — the `msedgewebview2.exe` that is not a
/// `--type=renderer`/`--type=gpu-process`/… child. A browser process going is a real crash.
pub fn page_host_processes() -> Vec<u32> {
    use std::collections::{HashMap, HashSet};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };

    let mut pairs: Vec<(u32, u32, String)> = Vec::new();
    // SAFETY: a snapshot of the process list, walked with the API's own struct; both are closed
    // before returning, and no pointer outlives the call that filled it.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szExeFile[..entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0)],
                );
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(snapshot);
    }

    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut names: HashMap<u32, String> = HashMap::new();
    for (pid, parent, name) in pairs {
        children.entry(parent).or_default().push(pid);
        names.insert(pid, name);
    }

    // Walk down from this process, keeping the WebView2 browsers.
    let mut browsers: HashMap<u32, u32> = HashMap::new(); // browser pid -> parent pid
    let mut seen: HashSet<u32> = HashSet::new();
    let mut queue = vec![std::process::id()];
    while let Some(pid) = queue.pop() {
        for &child in children.get(&pid).into_iter().flatten() {
            if !seen.insert(child) {
                continue;
            }
            queue.push(child);
            let is_webview = names
                .get(&child)
                .is_some_and(|name| name.eq_ignore_ascii_case("msedgewebview2.exe"));
            if is_webview {
                browsers.insert(child, pid);
            }
        }
    }

    // A WebView2 browser process has another msedgewebview2.exe under it (its renderers);
    // the renderers and GPU processes themselves have none. Keeping the ones that *have*
    // WebView2 children leaves the browser process of each WebView.
    let mut hosts: Vec<u32> = browsers
        .iter()
        .filter(|(pid, _)| children.get(pid).is_some_and(|kids| {
            kids.iter().any(|kid| {
                names
                    .get(kid)
                    .is_some_and(|name| name.eq_ignore_ascii_case("msedgewebview2.exe"))
            })
        }))
        .map(|(pid, _)| *pid)
        .collect();
    hosts.sort_unstable();
    hosts
}

pub fn page_processes() -> Vec<u32> {
    use std::collections::{HashMap, HashSet};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };

    let mut pairs: Vec<(u32, u32, String)> = Vec::new();
    // SAFETY: a snapshot of the process list, walked with the API's own struct; both are locals.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szExeFile[..entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0)],
                );
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(snapshot);
    }

    // Walk down from this process: everything reachable is ours, whatever starts it.
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut names: HashMap<u32, String> = HashMap::new();
    for (pid, parent, name) in pairs {
        children.entry(parent).or_default().push(pid);
        names.insert(pid, name);
    }
    let mut found = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut queue = vec![std::process::id()];
    while let Some(pid) = queue.pop() {
        for &child in children.get(&pid).into_iter().flatten() {
            if !seen.insert(child) {
                continue;
            }
            queue.push(child);
            if names
                .get(&child)
                .is_some_and(|name| name.eq_ignore_ascii_case("msedgewebview2.exe"))
            {
                found.push(child);
            }
        }
    }
    found.sort_unstable();
    found
}

/// Whether the process `game` (its pid; 0: no game) has a window showing: shown, not minimised, not cloaked
/// (on another virtual desktop). In front or not: Lossless Scaling's window is in front of a game it scales,
/// and a window over the game leaves it showing (owner 2026-10-28). Without a game, it counts as showing
/// (nothing to be away from).
fn is_shown(game: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible};
    use windows::core::BOOL;

    struct Looking {
        game: u32,
        shown: bool,
    }
    unsafe extern "system" fn each(window: HWND, looking: LPARAM) -> BOOL {
        // SAFETY: `looking` is the `Looking` below, alive through `EnumWindows`; the window is only asked about.
        unsafe {
            let looking = &mut *(looking.0 as *mut Looking);
            let mut owner = 0;
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner != looking.game || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
                return BOOL(1);
            }
            let mut cloaked = 0u32;
            let read = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            looking.shown = read.is_err() || cloaked == 0;
            // Found one showing: done.
            BOOL(i32::from(!looking.shown))
        }
    }

    if game == 0 {
        return true;
    }
    let mut looking = Looking { game, shown: false };
    // SAFETY: `each` only reads the windows and writes `looking`, which outlives the call. Stopping early makes
    // it return an error: what was found stands.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut looking as isize)) };
    looking.shown
}

/// Whether WestPlay can read the game (its pid): the rights its route, guidance and weather readers open it with
/// (`PROCESS_QUERY_INFORMATION | PROCESS_VM_READ`, route.rs). A game Windows keeps those from — one run as
/// administrator while WestPlay isn't — is the only case the player is told about: where the read is let through,
/// the game is read whatever its token says, and WestPlay doesn't work with a game Windows keeps it out of (owner
/// 2026-10-28). Told by the read, not by the token, as upstream 3.0 does: with UAC off every process is elevated,
/// WestPlay too, and they read each other freely, so nothing is said.
fn reads_game(game: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};
    if game == 0 {
        return false;
    }
    // SAFETY: a handle opened here and closed once, nothing read through it.
    unsafe {
        match OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, game) {
            Ok(process) => {
                let _ = CloseHandle(process);
                true
            }
            Err(_) => false,
        }
    }
}

/// Whether the process `game` (its pid; 0: no game) is running: the plugin clears its pid as the game closes,
/// and a game that crashed leaves it behind, its process gone.
fn is_running(game: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    if game == 0 {
        return false;
    }
    // SAFETY: a handle opened here, waited on without waiting (signalled: the process has ended), and closed.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, game) else { return false };
        let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(process);
        running
    }
}

/// TruckersMP's client modules (ETS2's, ATS's): one loaded in the game, it runs under TruckersMP.
const TRUCKERSMP_MODULES: &[&str] = &["core_ets2mp.dll", "core_atsmp.dll"];
/// How often a running game is looked at for TruckersMP until it's found.
const TRUCKERSMP_CHECK_EVERY: Duration = Duration::from_secs(5);

/// Whether the process `pid` has one of the modules `names` loaded (names compared ignoring case). Only the
/// game's list of modules is looked at, nothing in them.
fn has_module(pid: u32, names: &[&str]) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: the snapshot is closed once after use; `entry` is a local with its size set, as the calls require.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) else { return false };
        let mut entry = MODULEENTRY32W { dwSize: size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Module32FirstW(snapshot, &mut entry).is_ok();
        while more && !found {
            let length = entry.szModule.iter().position(|&c| c == 0).unwrap_or(entry.szModule.len());
            let module = String::from_utf16_lossy(&entry.szModule[..length]);
            found = names.iter().any(|name| module.eq_ignore_ascii_case(name));
            more = Module32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// How often the players around the player under TruckersMP may go to the page.
const NEARBY_POST_EVERY: Duration = Duration::from_millis(33);

/// `{"type":"nearby","server":…,"local":…,"players":[[id, x, z, heading], …]}`: TruckersMP's players around
/// the player (`server` its game server's id, `local` the player's own number; `null` for none: not under
/// TruckersMP, or its SDK not answering).
fn nearby_message(nearby: Option<&westplay_shared::Nearby>) -> String {
    match nearby {
        None => serde_json::json!({ "type": "nearby", "server": null, "local": null, "players": [] }).to_string(),
        Some(nearby) => serde_json::json!({
            "type": "nearby",
            "server": nearby.server,
            "local": nearby.local,
            "players": nearby
                .players()
                .iter()
                .map(|player| serde_json::json!([player.id, player.x, player.z, player.heading]))
                .collect::<Vec<_>>(),
        })
        .to_string(),
    }
}

/// `{"type":"cursor","host":…}`: whether the host draws the screen's cursor (`cursor`), or the page draws its own.
fn cursor_message(host: bool, point: Option<(f32, f32, bool)>) -> String {
    serde_json::json!({ "type": "cursor", "host": host, "point": point }).to_string()
}

/// `{"type":"truckersmp","on":…,"game":"ets2"}`: whether the game runs under TruckersMP (the page shows its other
/// players), and which game it is (`ets2`, `ats`; `null` while the plugin hasn't said): only that game's servers
/// are the player's.
fn truckersmp_message(on: bool, game: Option<westplay_setup::game::Kind>) -> String {
    serde_json::json!({ "type": "truckersmp", "on": on, "game": game }).to_string()
}

/// `{"type":"game","running":…}`: whether the game runs. As it closes, the page powers off (as with the
/// truck's electrics off) and forgets the game's last telemetry, so the next game starts it afresh.
fn game_message(running: bool) -> String {
    serde_json::json!({ "type": "game", "running": running }).to_string()
}

/// `{"type":"routeStops","id":…,"stops":[…]}`: the player's stops along the route `id`, by the index of
/// their map node in it (ascending): the game's waypoints (`waypoints`, map node uids) but those WestPlay put
/// in to hold a route it handed over (`hidden`), and but the destination (off a job, the game keeps it as the
/// last waypoint: seen 2026-10-21, at the route's last node). A waypoint not on the route is left out.
fn stops_message(id: Option<u32>, route: Option<&[u64]>, waypoints: &[u64], hidden: &[u64]) -> String {
    let mut stops: Vec<usize> = waypoints
        .iter()
        .filter(|uid| !hidden.contains(uid))
        .filter_map(|uid| route?.iter().position(|node| node == uid))
        .filter(|&at| route.is_some_and(|route| at + 1 < route.len()))
        .collect();
    stops.sort_unstable();
    stops.dedup();
    serde_json::json!({ "type": "routeStops", "id": id, "stops": stops }).to_string()
}

/// The most presses of a keybind the page is told of at once.
const MOST_KEYBIND_PRESSES: u32 = 10;

/// `{"type":"keybind","action":"volumeUp"|"volumeDown"|"playPause"|"nextTrack"|"previousTrack"}`: the player
/// pressed a keybind in the game, or `held` a volume key (`KEYBIND_HOLD_MS`): Volume up's the next song, Volume
/// down's the one before.
fn keybind_message(keybind: Keybind, held: bool) -> String {
    let action = match (keybind, held) {
        (Keybind::VolumeUp, false) => "volumeUp",
        (Keybind::VolumeDown, false) => "volumeDown",
        (Keybind::VolumeUp, true) => "nextTrack",
        (Keybind::VolumeDown, true) => "previousTrack",
        (Keybind::PlayPause, _) => "playPause",
        (Keybind::BrightnessDown, _) => "brightnessDown",
        (Keybind::BrightnessUp, _) => "brightnessUp",
    };
    serde_json::json!({ "type": "keybind", "action": action }).to_string()
}

/// `{"type":"keybind","action":"clusterToggle","count":n}`: the cluster's own key (I) pressed in the game while
/// WestPlay draws the truck's cluster — the page flips what its middle shows, the navigation map or the song Now
/// Playing shows (owner 2026-11-29). `n` is the plugin's own count of presses so far: the page can tell a press it
/// hasn't seen from one it has, even across the cabin page reloading (a truck changed) and the plugin's count
/// starting over.
fn cluster_toggle_message(count: u32) -> String {
    serde_json::json!({ "type": "keybind", "action": "clusterToggle", "count": count }).to_string()
}

/// `{"type":"gameShown","shown":…}`: whether the game's window shows (`is_shown`).
fn game_shown_message(shown: bool) -> String {
    serde_json::json!({ "type": "gameShown", "shown": shown }).to_string()
}

/// What Bilibili's player does, for the log (play_log.rs), from its state (-1 unstarted, 0 ended,
/// 1 playing, 2 paused, 3 buffering, 5 cued).
fn bilibili_heard(state: &bilibili::State) -> play_log::Heard<'_> {
    let doing = match state.state {
        1 => play_log::Doing::Playing,
        3 | -1 => play_log::Doing::Loading,
        _ => play_log::Doing::Paused,
    };
    play_log::Heard { doing, track: state.video.as_deref(), position: state.time }
}

/// What YouTube's player does, for the log (play_log.rs), from its state (-1 unstarted, 0 ended, 1 playing,
/// 2 paused, 3 buffering, 5 cued).
fn youtube_heard(state: &youtube::State) -> play_log::Heard<'_> {
    let doing = match state.state {
        1 => play_log::Doing::Playing,
        3 | -1 => play_log::Doing::Loading,
        _ => play_log::Doing::Paused,
    };
    play_log::Heard { doing, track: state.video.as_deref(), position: state.time }
}

/// Bilibili's player, started as the page first asks for it (on a WebView2 profile of its own),
/// or `None` if it couldn't start (the page says so).
fn start_bilibili<'a>(
    bilibili: &'a mut Option<bilibili::Bilibili>,
    stage: &Stage,
    config: &Config,
) -> Option<&'a bilibili::Bilibili> {
    if bilibili.is_none() {
        // A profile of its own: Bilibili's cookies are Bilibili's, apart from YouTube's.
        let user_data = config.data_dir.join("webview2-bilibili");
        match bilibili::Bilibili::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[bilibili] opened");
                *bilibili = Some(started)
            }
            Err(e) => startup::mark(&format!("host: Bilibili couldn't start: {e}")),
        }
    }
    bilibili.as_ref()
}

/// YouTube, started as it's first needed (on the profile the cabin page's WebView uses), or `None` if it
/// couldn't start.
fn start_youtube<'a>(
    youtube: &'a mut Option<youtube::YouTube>,
    stage: &Stage,
    config: &Config,
) -> Option<&'a youtube::YouTube> {
    if youtube.is_none() {
        let user_data = config.data_dir.join("webview2");
        match youtube::YouTube::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[youtube] opened");
                *youtube = Some(started)
            }
            Err(e) => startup::mark(&format!("host: YouTube couldn't start: {e}")),
        }
    }
    youtube.as_ref()
}

/// The web app's page for `site`, started as the page first shows it (on a WebView2 profile of the site's
/// own), or `None` if it couldn't start (the page says so).
/// QQ Music's own player (`ui/src/cabin/apps/qq`), started as its hidden page first asks for it (on a
/// WebView2 profile of its own), or `None` if it couldn't start.
fn start_qq_music<'a>(
    qq_music: &'a mut Option<qq_music::QqMusic>,
    stage: &Stage,
    config: &Config,
) -> Option<&'a qq_music::QqMusic> {
    if qq_music.is_none() {
        let user_data = config.data_dir.join("webview2-qq-music");
        match qq_music::QqMusic::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[qq music] opened");
                *qq_music = Some(started)
            }
            Err(error) => startup::mark(&format!("host: QQ Music couldn't start: {error}")),
        }
    }
    qq_music.as_ref()
}

fn start_webapp<'a>(
    webapp: &'a mut Option<webapp::WebApp>,
    site: webapp::Site,
    stage: &Stage,
    config: &Config,
) -> Option<&'a webapp::WebApp> {
    if webapp.is_none() {
        let user_data = config.data_dir.join(site.profile());
        match webapp::WebApp::start(stage, site, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[{}] opened", site.log_name());
                *webapp = Some(started)
            }
            Err(e) => startup::mark(&format!("host: {} couldn't start: {e}", site.name())),
        }
    }
    webapp.as_ref()
}

/// Apple Music's web player, started as the page first shows it (on a WebView2 profile of its own), or `None`
/// if it couldn't start.
fn start_apple_music<'a>(
    apple_music: &'a mut Option<apple_music::AppleMusic>,
    stage: &Stage,
    config: &Config,
) -> Option<&'a apple_music::AppleMusic> {
    if apple_music.is_none() {
        let user_data = config.data_dir.join("webview2-apple-music");
        match apple_music::AppleMusic::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[apple music] opened");
                *apple_music = Some(started)
            }
            Err(e) => startup::mark(&format!("host: Apple Music couldn't start: {e}")),
        }
    }
    apple_music.as_ref()
}

/// Player's own player, started as the page first plays (on the cabin page's profile, as YouTube Music's), the
/// songs of `music` served to it; or `None` if it couldn't start.
fn start_music_player<'a>(
    music_player: &'a mut Option<music_folder::Player>,
    stage: &Stage,
    config: &Config,
    music: Option<&std::path::Path>,
) -> Option<&'a music_folder::Player> {
    if music_player.is_none() {
        let user_data = config.data_dir.join("webview2");
        let page = config.data_dir.join("player-page");
        match music_folder::Player::start(stage, config.width, config.height, &user_data, &page, music) {
            Ok(started) => {
                log!("[player] opened");
                *music_player = Some(started)
            }
            Err(e) => startup::mark(&format!("host: Player couldn't start: {e}")),
        }
    }
    music_player.as_ref()
}

/// Safari's browser, started as the page first asks something of it (on a profile of its own: `webview2-safari`),
/// or `None` if it couldn't start.
fn start_safari<'a>(
    safari: &'a mut Option<safari::Safari>,
    config: &Config,
    cab: &OffscreenWebView,
) -> Option<&'a mut safari::Safari> {
    if safari.is_none() {
        let user_data = config.data_dir.join("webview2-safari");
        let pictures = config.data_dir.join("safari-tabs");
        // The cab's Google sign-in (YouTube's, YouTube Music's), Safari's too.
        let sign_in = safari::sign_in_of(cab, &safari::GOOGLE_SIGN_IN);
        match safari::Safari::start(config.width, config.height, &user_data, &pictures, sign_in) {
            Ok(started) => {
                log!("[safari] opened");
                *safari = Some(started)
            }
            Err(e) => startup::mark(&format!("host: Safari couldn't start: {e}")),
        }
    }
    safari.as_mut()
}

/// YouTube Music's web player, started as the page first shows it (on the cabin page's profile, as YouTube's:
/// they share the sign-in), or `None` if it couldn't start.
fn start_youtube_music<'a>(
    youtube_music: &'a mut Option<youtube_music::YouTubeMusic>,
    stage: &Stage,
    config: &Config,
) -> Option<&'a youtube_music::YouTubeMusic> {
    if youtube_music.is_none() {
        let user_data = config.data_dir.join("webview2");
        match youtube_music::YouTubeMusic::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[youtube music] opened");
                *youtube_music = Some(started)
            }
            Err(e) => startup::mark(&format!("host: YouTube Music couldn't start: {e}")),
        }
    }
    youtube_music.as_ref()
}

/// Live radio's player, started as the page first asks or plays (on the cabin page's profile), or `None` if it
/// couldn't start.
fn start_radio<'a>(radio: &'a mut Option<radio::Radio>, stage: &Stage, config: &Config) -> Option<&'a radio::Radio> {
    if radio.is_none() {
        let user_data = config.data_dir.join("webview2");
        match radio::Radio::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[radio] opened");
                *radio = Some(started)
            }
            Err(e) => startup::mark(&format!("host: Radio couldn't start: {e}")),
        }
    }
    radio.as_ref()
}

/// Spotify's web player, started as the page first shows it (on a WebView2 profile of its own: signing out
/// of Spotify forgets nothing else), or `None` if it couldn't start.
fn start_spotify<'a>(
    spotify: &'a mut Option<spotify::Spotify>,
    stage: &Stage,
    config: &Config,
) -> Option<&'a spotify::Spotify> {
    if spotify.is_none() {
        let user_data = config.data_dir.join("webview2-spotify");
        match spotify::Spotify::start(stage, config.width, config.height, &user_data) {
            Ok(started) => {
                log!("[spotify] opened");
                *spotify = Some(started)
            }
            Err(e) => startup::mark(&format!("host: Spotify couldn't start: {e}")),
        }
    }
    spotify.as_ref()
}

fn build_pipeline(
    stage: &Stage,
    bridge: &Arc<BridgeMapping>,
    luid: Option<LUID>,
    generation: u32,
) -> Result<Pipeline, Error> {
    let gpu = Gpu::new(luid)?;
    let shared = Arc::new(SharedFrame::new(
        &gpu,
        westplay_shared::SCREEN_WIDTH,
        westplay_shared::FRAME_HEIGHT,
        generation,
    )?);
    let capture = Capture::start(&gpu, &stage.visual()?, shared, bridge.clone())?;
    Ok(Pipeline { gpu, capture })
}

/// The GPU the game renders on, once the plugin has published it.
fn game_adapter(bridge: &BridgeMapping) -> Option<LUID> {
    let plugin = &bridge.bridge().plugin;
    if plugin.pid.load(Ordering::Acquire) == 0 {
        return None;
    }
    let luid = LUID {
        LowPart: plugin.adapter_luid_low.load(Ordering::Relaxed),
        HighPart: plugin.adapter_luid_high.load(Ordering::Relaxed),
    };
    (luid.LowPart != 0 || luid.HighPart != 0).then_some(luid)
}

/// The page where the screen the game draws WestPlay on has it (`layout`, the bridge's `screen_layout`, 0 until one has
/// been drawn: as it was), in `truck` (a bus's Gps part its glass: `westplay_shared::page_place`), if that's not where
/// it is (`placed`): the stage's page, the cab's page laid out at its size, the pointer within it.
fn place_page(
    layout: u32,
    truck: Option<&TruckInfo>,
    placed: &mut westplay_shared::PagePlace,
    stage: &Stage,
    webview: &OffscreenWebView,
    pointer: &mut Pointer,
) {
    let Some(index) = westplay_shared::screen_index(layout) else { return };
    let place = westplay_shared::page_place(index, truck.map_or("", |truck| truck.id.as_str()));
    if place == *placed {
        return;
    }
    *placed = place;
    let westplay_shared::PagePlace { left, top, width, columns, rows, height } = place;
    log!("the page laid out {width}x{height}, shown in the frame's {columns}x{rows} from ({left}, {top})");
    let _ = stage.set_page_place(place);
    let _ = webview.place(0.0, 0.0, width, height);
    pointer.set_size(width, height);
}

/// `{"type":"screen","layout":"scania-2025"}`: which kind of screen the game draws WestPlay on, from the
/// bridge's `screen_layout` (`null` until a screen has been drawn).
fn screen_message(layout: u32, bundled: &[([u32; 2], bool)]) -> String {
    let id = match layout_name(layout) {
        // Preserve this bundled display's appearance and lack of a map layer.
        Some("gps-compat") => Some("tablet"),
        id => id,
    };
    let mut message = serde_json::json!({ "type": "screen", "layout": id });
    if let Some(receiver) = westplay_shared::screen_index(layout).and_then(westplay_shared::receiver::Receiver::from_index) {
        let address = receiver.texture().into();
        if bundled.contains(&(address, true)) {
            message["tablet"] = true.into();
        }
    }
    message.to_string()
}

/// Some vehicles play their own welcome animation on the dashboard glass.
/// Arm on a real off state so attaching to a running truck does not replay it.
#[derive(Default)]
struct NativeWelcome {
    armed: bool,
    elapsed: Duration,
    last: Option<Instant>,
}

impl NativeWelcome {
    fn waiting(&mut self, delay_ms: u16, telemetry: &Telemetry, now: Instant) -> bool {
        if !telemetry.electric_enabled {
            *self = Self { armed: true, ..Self::default() };
            return delay_ms != 0;
        }
        if !self.armed || delay_ms == 0 {
            self.armed = false;
            return false;
        }
        if telemetry.paused {
            self.last = None;
        } else if let Some(previous) = self.last.replace(now) {
            self.elapsed += now.saturating_duration_since(previous);
        }
        self.armed = self.elapsed < Duration::from_millis(u64::from(delay_ms));
        self.armed
    }
}

/// The plugin knows only the current vehicle's explicitly registered texture
/// addresses. Artwork and handover remain in the browser process.
fn receiver_registry(
    truck: &TruckInfo,
    profiles: &westplay_setup::profiles::GpsReceivers,
    bundled: &[([u32; 2], bool)],
) -> westplay_shared::receiver::Registry {
    let id = truck.id.as_str();
    let entry = profiles.get(id.strip_prefix("vehicle.").unwrap_or(id));
    let mut registry = westplay_shared::receiver::Registry::new(truck.id, entry.is_some());
    for &(address, tablet) in bundled {
        if tablet {
            registry.register_tablet(address);
        } else {
            registry.register(address);
        }
    }
    if let Some(entry) = entry {
        for &address in entry.controllers.iter().chain(&entry.mirrors) {
            registry.register(address);
        }
    }
    registry
}

/// Distinguish two vehicles with the same model locally. Neither the plate
/// nor its country is part of the UI message. Empty SDK reports and changes
/// to the driver's seat or fuel capacity do not identify a different vehicle.
fn vehicle_changed(last: &mut Option<TruckInfo>, truck: TruckInfo) -> bool {
    fn model(truck: &TruckInfo) -> &str {
        let id = truck.id.as_str();
        id.strip_prefix("vehicle.").unwrap_or(id)
    }
    if model(&truck).is_empty() {
        return false;
    }
    let Some(previous) = last.as_ref() else {
        *last = Some(truck);
        return false;
    };
    if model(previous) != model(&truck) {
        *last = Some(truck);
        return true;
    }
    if truck.plate.as_str().is_empty() {
        return false;
    }
    let different_country = !previous.plate_country.as_str().is_empty() && !truck.plate_country.as_str().is_empty()
        && previous.plate_country != truck.plate_country;
    let changed = !previous.plate.as_str().is_empty() && (previous.plate != truck.plate || different_country);
    if changed || previous.plate.as_str().is_empty() || !truck.plate_country.as_str().is_empty() {
        *last = Some(truck);
    }
    changed
}

fn layout_name(layout: u32) -> Option<&'static str> {
    westplay_shared::screen_index(layout).and_then(westplay_shared::layout_id)
}

/// the settings the cabin page applies itself (its refresh rate is the rate it draws its map at,
/// `maps/frameCap.ts`, and the performance mode is what it gives up for it; what the capture publishes at is
/// the host's own). Its language is among them too: one chosen, or `null`, the game's.
fn settings_message(settings: &settings::Settings) -> String {
    serde_json::json!({
        "type": "settings",
        "truckStrip": settings.screen.truck_strip,
        "cluster": settings.screen.cluster,
        "refreshRate": settings.screen.refresh_rate,
        "wallpaper": settings.look.wallpaper,
        "iconSet": settings.look.icon_set,
        "iconStyle": settings.look.icon_style,
        "equalizer": settings.sound.equalizer.clamped(),
        "equalizerCustom": settings.sound.custom,
        "spatial": settings.sound.spatial,
        "buildings": settings.map.buildings,
        "roads": settings.map.roads,
        "language": settings.language.as_ref().map(|code| code.as_str()),
    })
    .to_string()
}

/// `{"type":"customize","wallpapers":[…],"iconSets":[…]}`: the player's own wallpapers and icon sets
/// (`customize::Customizations`), their files at `https://westplay.customize/`.
fn customize_list_message(customizations: &customize::Customizations) -> String {
    let mut message = serde_json::to_value(customizations).unwrap_or_default();
    message["type"] = "customize".into();
    message.to_string()
}

/// How many times the cab's WebView is started before WestPlay's engine gives up, and the pause between.
const CAB_TRIES: u32 = 3;
const CAB_RETRY_AFTER: Duration = Duration::from_secs(2);
/// After "invalid state" (another process's browser of the cab's profile still running): how many times, and the
/// pause between, so that browser has gone.
const CAB_TRIES_AFTER_INVALID_STATE: u32 = 5;
const CAB_INVALID_STATE_WAIT: Duration = Duration::from_secs(3);

/// Create the optional instrument page in the cabin's profile. Attach it only after setup succeeds.
fn cluster_webview(
    stage: &Stage,
    cabin: &OffscreenWebView,
    root: &std::path::Path,
    maps: &std::path::Path,
) -> Result<OffscreenWebView, Error> {
    if !root.join("cluster.html").is_file() {
        return Err("missing cluster.html".into());
    }
    let view = OffscreenWebView::in_environment(
        stage,
        westplay_shared::SCREEN_WIDTH,
        westplay_shared::CLUSTER_PAGE_HEIGHT,
        cabin.environment().clone(),
    )?;
    view.map_folder("westplay.cabin", root)?;
    view.map_folder_to_any_page("westplay.maps", maps)?;
    view.navigate(&page_address(root, "cluster.html"))?;
    stage.set_cluster_place(westplay_shared::CLUSTER_PAGE_HEIGHT)?;
    stage.add_cluster(&view)?;
    startup::mark("host: cluster page requested");
    Ok(view)
}

/// The cab's WebView, started again after a failure ([`CAB_TRIES`]), each failure logged: WebView2's browser can take
/// too long to start once (a player's ended "This operation returned because the timeout period expired", 0x800705B4,
/// 2026-11-11). "Invalid state" ([`webview::invalid_state`]) is a browser of the cab's profile still running with
/// other options, which starting again can't change while it runs; at WestPlay's start it's another process's (the
/// WestPlay the installer closed, its browser not gone yet: a player's engine stopped there 37 ms in, and with it the
/// maps the installation was to prepare, 2026-11-16), so it's waited out ([`CAB_TRIES_AFTER_INVALID_STATE`]).
fn cab_webview(stage: &Stage, width: u32, height: u32, user_data: &std::path::Path) -> Result<OffscreenWebView, Error> {
    let mut tried = 1;
    loop {
        match OffscreenWebView::new(stage, width, height, user_data) {
            Ok(view) => return Ok(view),
            Err(error) if webview::invalid_state(&error) && tried < CAB_TRIES_AFTER_INVALID_STATE => {
                log!(
                    "the cab's browser (WebView2) didn't start (try {tried} of {CAB_TRIES_AFTER_INVALID_STATE}): \
                     {error}; another browser of its profile is still running: waiting for it to go"
                );
                std::thread::sleep(CAB_INVALID_STATE_WAIT);
                tried += 1;
            }
            Err(error) if tried < CAB_TRIES && !webview::invalid_state(&error) => {
                log!(
                    "the cab's browser (WebView2) didn't start (try {tried} of {CAB_TRIES}): {error}; starting it again"
                );
                std::thread::sleep(CAB_RETRY_AFTER);
                tried += 1;
            }
            Err(error) => {
                let tries = if webview::invalid_state(&error) { CAB_TRIES_AFTER_INVALID_STATE } else { CAB_TRIES };
                log!("the cab's browser (WebView2) didn't start (try {tried} of {tries}): {error}");
                return Err(error);
            }
        }
    }
}

/// Messages from the cabin page (`PageMessage` in ui/src/shared/host.ts).
#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum PageMessage {
    /// Posted when the page (re)loads.
    Ready,
    /// A startup stage the page reached (the boot screens shown), for the startup log (`startup`).
    Startup { stage: String },
    /// A line for the host's log from the cabin page: what it decided and when (the players' power pause and
    /// resume, a site's own answer), where the player's log can show it.
    Log { text: String },
    /// Whether WestPlay is open on the truck's screen: posted as the page loads and whenever it changes.
    Westplay { open: bool },
    /// The wallpaper chosen in the cab's Settings (an id: `wallpapers.ts`), to keep with the settings.
    Wallpaper { id: String },
    /// The truck's information bar beside WestPlay, kept or not, chosen in the cab's Settings (Appearance).
    TruckStrip { strip: settings::TruckStrip },
    /// How often WestPlay's screen is redrawn for the game, chosen in the cab's Settings (Display &
    /// Performance): 60 Hz, 30 Hz to lighten the load, or the display's own rate, where every frame the page
    /// draws reaches the game (`settings::RefreshRate`).
    RefreshRate { rate: settings::RefreshRate },
    /// Whether WestPlay draws its page on the truck's instrument cluster, chosen in the cab's Settings (Display &
    /// Performance › Instrument Cluster): the plugin fills the cluster's texture and the frame's bottom half is
    /// drawn while it is (`settings::ScreenSettings::cluster`).
    Cluster { on: bool },
    /// Whether the next traffic light is read and shown (Settings › Maps): off, the host stops reading the
    /// game's memory and the worker closes its handle.
    TrafficLights { on: bool },
    /// Whether the screen gives up some of its effects to run lighter, chosen in the cab's Settings (Display &
    /// Whether the cabin's own Chinese input method is taking the player's own keys for the *page's* field
    /// (the cabin keyboard is in Chinese and a site's field is selected): while it is, the host keeps those
    /// keys out of the page — the page's own field would take the letters the composition reads
    /// (`ui/src/cabin/keyboard/pinyin.ts`).
    Ime { on: bool },
    /// The players' tone, set in the cab's Settings (Equalizer): the player's curve (bass, mid and treble, dB
    /// each), and whether it plays (Custom) or the speakers as tuned (Recommended).
    Equalizer {
        #[serde(flatten)]
        equalizer: speakers::Equalizer,
        #[serde(default)]
        custom: bool,
    },
    /// The truck's speakers, on or off, set in the cab's Settings (Sound): off, no speakers are passed to the
    /// players, so a page plays its sound as it is (stereo), through the tone and the cab's walls alone.
    Spatial { on: bool },
    /// The music's spectrum wanted (the cab's Equalizer open) or not: the players measure it, and it's passed
    /// on to the page as they say it.
    Spectrum { on: bool },
    /// The screen's brightness, set in the cab's Settings (Appearance): the slider's place, 0 to 1
    /// (`brightness::light`). Posted as the page loads and whenever it changes.
    Brightness { level: f32 },
    /// Whether what's under the cursor is light (it's drawn dark there: `cursor`).
    CursorLight { light: bool },
    /// Where the cursor may be seen (`cursor::Area`): the CarPlay area, under its black corners.
    CursorArea { area: cursor::Area },
    /// A command for YouTube's player (`youtube`): what to play, where it shows, and so on.
    Youtube { command: youtube::Command },
    /// A command for Bilibili's player (`bilibili`): what to play, where it shows, and so on.
    Bilibili { command: bilibili::Command },
    /// A command for Spotify's web player (`spotify`): its sign-in, a question, its controls.
    Spotify { command: spotify::Command },
    /// A command for Apple Music's web player (`appleMusic`): its sign-in, a question, its controls.
    AppleMusic { command: apple_music::Command },
    /// A command for YouTube Music's web player (`youtubeMusic`): its sign-in, a question, its controls.
    YoutubeMusic { command: youtube_music::Command },
    /// A command for the web app (`webApp`): a streaming site's own page (Bilibili, QQ Music, NetEase Cloud
    /// Music), where it shows and what it does.
    WebApp { command: webapp::Command },
    /// A command for Player's own player (`player`): what to play from the music folder, its controls.
    Player { command: music_folder::Command },
    /// A command for live radio (`radio`): directory/schedule questions, stream playback, volume.
    Radio { command: radio::Command },
    /// What the Safari app asks of its pages (`safari`): a tab shown, loaded, typed into, and so on.
    Safari { command: safari::Command },
    /// A command for QQ Music's own player (`qqMusic`): its questions, what it plays, how.
    QqMusic { command: qq_music::Command },
    /// The page asks for NetEase Cloud Music's layer: its port, so it can start asking it
    /// (`netease_music`, `netease_layer`). Answered with the `netease` message.
    NeteasePort,
    /// The page asks the layer to forget its account (the layer itself is told over the loopback).
    NeteaseSignOut,    /// The text field selected on the page, a number that changes with every selection (0: none), for the
    /// player's own keyboard to type into (`typing`).
    Typing { selection: u32 },
    /// A change to the game's route (Maps' search): at a map node (its uid in hex) to go or add a stop; `id`
    /// comes back with the game's answer (`route_change`).
    Route { id: u32, action: PageRouteAction, node: Option<String> },
    /// The routes to a map node (its uid in hex), or to `also` if a route comes to that last (the other end of the lane
    /// past the place), from where the truck is, to offer before Go (`planner`); `id` comes back with them.
    Routes { id: u32, node: String, also: Option<String> },
    /// Go along the route at `index` of those offered for request `id`: handed to the game's GPS
    /// (`handover`); `{"type":"followed"}` comes back once the game follows it, or won't.
    Follow { id: u32, index: usize },
    /// What stopping at each of these map nodes (uids in hex) would add to the trip the game's route makes
    /// (`planner`); `{"type":"detours"}` comes back with `id`.
    Detours { id: u32, nodes: Vec<String> },
}

/// A route being handed to the game's GPS: the page's request, the hand-over (the route picked and the
/// waypoints holding the game to it), where each of the route's nodes is, and, once the game took the last
/// change, when and the game's route number then (its next route is compared).
struct Following {
    id: u32,
    handover: handover::Handover,
    positions: Vec<[f32; 2]>,
    answered: Option<(Instant, Option<u32>)>,
}

/// Marks a route request as the hand-over's own (its answer isn't the page's).
const FOLLOWING: u32 = 1 << 31;

/// `{"type":"followed","id":4,"follows":true,"answer":"done"}`: whether the game's GPS follows the route the
/// player picked (`answer`: "ownWay" when it takes another way however held, else the game's answer).
fn followed_message(id: u32, follows: bool, answer: &str) -> String {
    serde_json::json!({ "type": "followed", "id": id, "follows": follows, "answer": answer }).to_string()
}

/// What the page asks of the game's route.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum PageRouteAction {
    AddStop,
    Go,
    End,
}

impl From<PageRouteAction> for westplay_shared::RouteAction {
    fn from(action: PageRouteAction) -> Self {
        match action {
            PageRouteAction::AddStop => Self::AddStop,
            PageRouteAction::Go => Self::Go,
            PageRouteAction::End => Self::End,
        }
    }
}

/// `{"type":"westplay","open":true}`: open (or close) WestPlay on the truck's screen.
fn westplay_message(open: bool) -> String {
    serde_json::json!({ "type": "westplay", "open": open }).to_string()
}

fn parse_page_message(message: &str) -> Option<PageMessage> {
    serde_json::from_str(message).ok()
}

/// What the player's latest save says, for the page: `{"type":"garages","owned":["calais",...],
/// "headquarters":"calais"}` (the cities whose garages they own, and their headquarters', `null` if none),
/// `{"type":"mapBlock","hvt":true,"language":"tr_tr"}` (they play on a map by HVT, which WestPlay
/// doesn't allow, and the game's language to say so in), `{"type":"timeZones","on":true}` (their profile has
/// the game's time zones on: the clock is the time where the truck is), and `{"type":"units","mph":true}` (its
/// units are miles and mph; `null`: its options don't say).
fn player_messages_for(player: &Player) -> Vec<String> {
    let garages = &player.garages;
    vec![
        serde_json::json!({ "type": "garages", "owned": garages.owned, "headquarters": garages.headquarters })
            .to_string(),
        serde_json::json!({ "type": "mapBlock", "hvt": player.hvt_map, "language": player.language }).to_string(),
        serde_json::json!({ "type": "timeZones", "on": player.time_zones }).to_string(),
        serde_json::json!({ "type": "units", "mph": player.mph }).to_string(),
    ]
}

fn receivers_message(profiles: &westplay_setup::profiles::GpsReceivers) -> String {
    use base64::Engine as _;
    let receivers: std::collections::BTreeMap<_, _> = profiles.iter().map(|(id, entry)| {
        let mut value = serde_json::json!({ "navigation": entry.navigation, "splash": entry.splash });
        if let Some(png) = &entry.logo {
            value["logo"] = base64::engine::general_purpose::STANDARD.encode(png).into();
        }
        (id, value)
    }).collect();
    serde_json::json!({ "type": "gpsReceivers", "receivers": receivers }).to_string()
}

/// The game's weather for the page:
/// `{"type":"weather","weather":{"now":"clear","coming":"rain","changeIn":102,"wetness":0}}` (the weather
/// there is and the one it's turning to, game minutes to its next change and how wet the roads are in
/// percent, each `null` when not read), or `{"type":"weather","weather":null}` when it can't be read.
fn weather_message_for(weather: Option<Weather>) -> String {
    let sky = |sky: Sky| match sky {
        Sky::Clear => "clear",
        Sky::Rain => "rain",
    };
    let weather = weather.map(|w| {
        serde_json::json!({ "now": sky(w.now), "coming": sky(w.coming), "changeIn": w.change_in, "wetness": w.wetness })
    });
    serde_json::json!({ "type": "weather", "weather": weather }).to_string()
}

/// The game's route for the page: `{"type":"route","id":5,"nodes":[[x,z,forward x,forward z,distance
/// left,height],...]}` (its map nodes in order, metres; `"nodes":null` without a route), `{"type":"routePaths",
/// "id":5,"paths":[[2,[[x,z],...]],...],"maneuvers":[[2,"roundabout",-90.0,3],...],"shifts":[[3,6.5],...]}` (the ways through its
/// junctions, turns, lane shifts and the coach arrivals' verified parking positions and spans),
/// `{"type":"offeredWays","id":7,"index":1,"nodes":[[x,z,forward x,forward z],...],"paths":...,"shifts":...}` (one of the
/// routes offered for a `routes` request) and `{"type":"routeNext","next":3}` (the next node ahead of the truck).
fn route_message_for(update: &RouteUpdate) -> String {
    let rounded = |shifts: &[(usize, f32)]| -> Vec<(usize, f32)> {
        shifts.iter().map(|&(node, shift)| (node, (shift * 100.0).round() / 100.0)).collect()
    };
    match update {
        RouteUpdate::Route { id, nodes, coach_stops, leg_ratio, .. } => {
            let nodes: Vec<[f32; 6]> = nodes
                .iter()
                .map(|n| [n.position[0], n.position[1], n.forward[0], n.forward[1], n.distance_left, n.height])
                .collect();
            // A Coaches job marks its waypoints along the route (PR #6): the page highlights up to the
            // next one and draws the rest dimmer. `legRatio`: the next stop's share of the route's driving
            // time on the played map's roads, for the timetable's arrival (the game's own count, not an estimate).
            serde_json::json!({
                "type": "route",
                "id": id,
                "nodes": nodes,
                "activeEnd": coach_stops.first(),
                "coachStops": coach_stops,
                "legRatio": leg_ratio,
            })
            .to_string()
        }
        RouteUpdate::Paths { id, paths, maneuvers, shifts, coach_anchors } => {
            let maneuvers: Vec<_> = maneuvers
                .iter()
                .map(|(span, maneuver, lanes)| {
                    let exit = match maneuver.turn {
                        Turn::Roundabout(exit) => Some(exit),
                        _ => None,
                    };
                    let mut turn = vec![
                        serde_json::json!(span),
                        serde_json::json!(maneuver.turn.name()),
                        serde_json::json!(maneuver.angle.round()),
                        serde_json::json!(exit),
                    ];
                    if !lanes.is_empty() {
                        let lanes: Vec<_> = lanes
                            .iter()
                            .map(|lane| {
                                (
                                    lane.directions.iter().map(|direction| direction.name()).collect::<Vec<_>>(),
                                    lane.recommended,
                                )
                            })
                            .collect();
                        turn.push(serde_json::json!(lanes));
                    }
                    turn
                })
                .collect();
            let shifts = rounded(shifts);
            let coach_anchors: Vec<_> =
                coach_anchors.iter().map(|anchor| (anchor.node, anchor.position, anchor.span)).collect();
            serde_json::json!({
                "type": "routePaths", "id": id, "paths": paths, "maneuvers": maneuvers,
                "shifts": shifts, "coachAnchors": coach_anchors,
            })
            .to_string()
        }
        RouteUpdate::Offered { id, index, route } => {
            let nodes: Vec<[f32; 4]> =
                route.nodes.iter().zip(&route.ways.forward).map(|(at, way)| [at[0], at[1], way[0], way[1]]).collect();
            let paths: Vec<_> = route.ways.junctions.iter().map(|junction| (junction.span, &junction.path)).collect();
            let shifts = rounded(&route.ways.shifts);
            serde_json::json!({ "type": "offeredWays", "id": id, "index": index, "nodes": nodes, "paths": paths, "shifts": shifts })
                .to_string()
        }
        RouteUpdate::Next(next) => serde_json::json!({ "type": "routeNext", "next": next }).to_string(),
        RouteUpdate::None => serde_json::json!({ "type": "route", "id": null, "nodes": null }).to_string(),
    }
}

fn same_luid(a: LUID, b: LUID) -> bool {
    a.LowPart == b.LowPart && a.HighPart == b.HighPart
}

/// Messages one [`pump_messages`] pass takes before it hands the host's turn back, and how long one may take.
///
/// A window that keeps asking to be drawn (WebView2, while the page under the mouse is dragged) refills this
/// thread's queue at least as fast as a pass drains it: a pass that ended only with the queue would then never
/// end, and the host's turn would never come again — no frames, so the truck's screen went blank until the
/// queue let up (it did not: PL 2026-10-27, QQ Music's volume slider). Both limits keep the pass short enough
/// for a frame after it.
const PUMP_MESSAGES_MOST: u32 = 64;
const PUMP_TIME_MOST: Duration = Duration::from_millis(4);

/// [`pump_messages`] passes that ended on their limit, not on an empty queue: logged (rarely) as a sign of a
/// page's own queue filling faster than the host drains it.
static PUMP_CAPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn pump_messages() {
    let started = Instant::now();
    let mut taken = 0;
    // SAFETY: this thread's own messages, each passed on as Windows hands it; `msg` is a local.
    unsafe {
        let mut msg = MSG::default();
        while taken < PUMP_MESSAGES_MOST
            && started.elapsed() < PUMP_TIME_MOST
            && PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool()
        {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            taken += 1;
        }
    }
    if taken == PUMP_MESSAGES_MOST || started.elapsed() >= PUMP_TIME_MOST {
        let capped = PUMP_CAPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if capped == 1 || capped % 2000 == 0 {
            log!("messages: the queue filled faster than it could be drained ({capped} passes cut short, {taken} taken, {} ms)", started.elapsed().as_millis());
        }
    }
}

/// A language tag as the cab asks the web players to answer in (`de`, `pt-PT`, `es-419`, `zh-Hans-CN`): a
/// language's letters, then up to two parts of letters or digits, each after a `-`. Nothing else of the cab's
/// goes into a page's requests as a language.
pub(crate) fn is_language_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let language = parts.next().unwrap_or_default();
    let rest: Vec<&str> = parts.collect();
    (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_alphabetic())
        && rest.len() <= 2
        && rest.iter().all(|part| (2..=4).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::{PageMessage, PageRouteAction, parse_page_message, screen_message, settings_message};

    #[test]
    fn a_language_tag_is_a_language_and_up_to_two_parts() {
        for tag in ["tr", "de", "en-GB", "pt-PT", "es-419", "sr-Latn", "zh-TW", "zh-Hans-CN", "fil"] {
            assert!(super::is_language_tag(tag), "{tag}");
        }
        for tag in ["", "d", "tr&x=1", "de_DE", "de-", "-de", "de-DE-x-y", "de-ABCDE", "de DE", "deutsch"] {
            assert!(!super::is_language_tag(tag), "{tag}");
        }
    }

    #[test]
    fn a_game_westplay_reads_isnt_one_to_start_again() {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        assert!(!super::reads_game(0));
        // This test, run as the player runs WestPlay (not as administrator): its own process is read, its game
        // would be too.
        // SAFETY: a plain query.
        let this = unsafe { GetCurrentProcessId() };
        assert!(super::reads_game(this));
    }

    /// Every process on this PC, read or kept from WestPlay, for a look by eye (`--ignored --nocapture`): the
    /// system's own services kept from it, the player's own programs read.
    #[test]
    #[ignore]
    fn lists_which_processes_westplay_reads() {
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        };
        // SAFETY: a snapshot walked with an entry of its size set, as the calls require.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
                let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
                println!("{:>6} {:<6} {name}", entry.th32ProcessID, super::reads_game(entry.th32ProcessID));
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
        }
    }

    #[test]
    fn the_game_shows_while_its_window_does_in_front_or_not() {
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_HIDE, SW_MINIMIZE, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE,
            WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;
        // SAFETY: a plain query.
        let this = unsafe { GetCurrentProcessId() };
        // No game: nothing to be away from.
        assert!(super::is_shown(0));
        // No window of its own yet.
        assert!(!super::is_shown(this));
        // SAFETY: a window of this test's own, shown, minimised, hidden and destroyed here.
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("game"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                200,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            // Shown without being brought to the front: it shows.
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            assert!(super::is_shown(this));
            let _ = ShowWindow(window, SW_MINIMIZE);
            assert!(!super::is_shown(this));
            let _ = ShowWindow(window, SW_HIDE);
            assert!(!super::is_shown(this));
            let _ = DestroyWindow(window);
        }
    }

    #[test]
    fn the_players_stops_are_the_waypoints_but_westplays_and_the_destination() {
        let route = [10, 11, 12, 13, 14, 15];
        // The game's: a stop at 13, WestPlay's own at 11, another stop at 12, the destination at 15, one off
        // the route.
        let message = super::stops_message(Some(7), Some(&route), &[13, 11, 12, 15, 99], &[11]);
        assert_eq!(message, r#"{"id":7,"stops":[2,3],"type":"routeStops"}"#);
        // No route: none.
        assert_eq!(super::stops_message(None, None, &[13], &[]), r#"{"id":null,"stops":[],"type":"routeStops"}"#);
    }

    #[test]
    fn reads_the_pages_messages() {
        assert_eq!(parse_page_message(r#"{"type":"ready"}"#), Some(PageMessage::Ready));
        // The PC's own music apps aren't followed (removed 2026-10-17): their controls are no message.
        assert_eq!(parse_page_message(r#"{"type":"media","source":"AppleMusic.exe","action":"playPause"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"startup","stage":"power splash"}"#),
            Some(PageMessage::Startup { stage: "power splash".into() })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"westplay","open":false}"#),
            Some(PageMessage::Westplay { open: false })
        );
        assert_eq!(parse_page_message(r#"{"type":"westplay"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"brightness","level":0.4}"#),
            Some(PageMessage::Brightness { level: 0.4 })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"wallpaper","id":"custom:Dusk"}"#),
            Some(PageMessage::Wallpaper { id: "custom:Dusk".into() })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"truckStrip","strip":"off"}"#),
            Some(PageMessage::TruckStrip { strip: crate::settings::TruckStrip::Off })
        );
        assert_eq!(parse_page_message(r#"{"type":"truckStrip","strip":"sideways"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"refreshRate","rate":"30"}"#),
            Some(PageMessage::RefreshRate { rate: crate::settings::RefreshRate::Hz30 })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"refreshRate","rate":"display"}"#),
            Some(PageMessage::RefreshRate { rate: crate::settings::RefreshRate::Display })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"trafficLights","on":false}"#),
            Some(PageMessage::TrafficLights { on: false })
        );
        // A rate WestPlay doesn't offer is no message at all (and 60 by default in the settings file).
        assert_eq!(parse_page_message(r#"{"type":"refreshRate","rate":"144"}"#), None);
        assert_eq!(parse_page_message(r#"{"type":"refreshRate"}"#), None);
        // The cabin's own input method taking the player's keys for the page's field (and letting go).
        assert_eq!(parse_page_message(r#"{"type":"ime","on":true}"#), Some(PageMessage::Ime { on: true }));
        assert_eq!(parse_page_message(r#"{"type":"ime","on":false}"#), Some(PageMessage::Ime { on: false }));
        assert_eq!(parse_page_message(r#"{"type":"ime"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"equalizer","bass":-3,"mid":0,"treble":2,"custom":true}"#),
            Some(PageMessage::Equalizer {
                equalizer: crate::speakers::Equalizer { bass: -3, mid: 0, treble: 2 },
                custom: true
            })
        );
        // A band not said is flat; one past a byte is no message (one past the range is kept to it as it's set).
        assert_eq!(
            parse_page_message(r#"{"type":"equalizer","bass":4}"#),
            Some(PageMessage::Equalizer {
                equalizer: crate::speakers::Equalizer { bass: 4, mid: 0, treble: 0 },
                custom: false
            })
        );
        assert_eq!(parse_page_message(r#"{"type":"equalizer","bass":400}"#), None);
        assert_eq!(parse_page_message(r#"{"type":"spatial","on":false}"#), Some(PageMessage::Spatial { on: false }));
        assert_eq!(parse_page_message(r#"{"type":"spatial","on":true}"#), Some(PageMessage::Spatial { on: true }));
        // No flag said: no message (the speakers stay as they are).
        assert_eq!(parse_page_message(r#"{"type":"spatial"}"#), None);
        assert_eq!(parse_page_message(r#"{"type":"spatial","on":"off"}"#), None);
        assert_eq!(parse_page_message(r#"{"type":"spectrum","on":true}"#), Some(PageMessage::Spectrum { on: true }));
        assert_eq!(
            parse_page_message(r#"{"type":"cursorLight","light":true}"#),
            Some(PageMessage::CursorLight { light: true })
        );
        assert_eq!(
            parse_page_message(
                r#"{"type":"cursorArea","area":{"left":2,"top":2,"right":1278,"bottom":718,"radius":76.7}}"#
            ),
            Some(PageMessage::CursorArea {
                area: crate::cursor::Area { left: 2.0, top: 2.0, right: 1278.0, bottom: 718.0, radius: 76.7 }
            })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"route","id":3,"action":"addStop","node":"478ef4c4cd160002"}"#),
            Some(PageMessage::Route { id: 3, action: PageRouteAction::AddStop, node: Some("478ef4c4cd160002".into()) })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"route","id":4,"action":"end"}"#),
            Some(PageMessage::Route { id: 4, action: PageRouteAction::End, node: None })
        );
        assert_eq!(parse_page_message(r#"{"type":"route","id":5,"action":"teleport"}"#), None);
        assert_eq!(
            parse_page_message(r#"{"type":"typing","selection":3}"#),
            Some(PageMessage::Typing { selection: 3 })
        );
        assert_eq!(
            parse_page_message(r#"{"type":"youtube","command":{"action":"pause"}}"#),
            Some(PageMessage::Youtube { command: crate::youtube::Command::Pause })
        );
        assert_eq!(parse_page_message(r#"{"type":"other"}"#), None);
        assert_eq!(parse_page_message("not json"), None);
    }

    #[test]
    fn only_one_westplay_claims_the_session() {
        // A name of the test's own (a WestPlay may be running on this PC).
        let name = windows::core::w!(r"Local\WestPlay.Instance.Test");
        let first = super::Instance::claim_named(name).expect("the first claims it");
        assert!(super::Instance::claim_named(name).is_none(), "a second must not");
        drop(first);
        assert!(super::Instance::claim_named(name).is_some(), "once let go, it can be claimed again");
    }

    #[test]
    fn tells_the_page_truckersmps_players_around_the_player() {
        use westplay_shared::{Nearby, NearbyPlayer};
        let mut nearby = Nearby { frame: 9, server: 4, local: 113, count: 1, ..Nearby::default() };
        nearby.players[0] = NearbyPlayer { id: 7, heading: 0.25, x: -6175.5, z: 2139.0 };
        assert_eq!(
            super::nearby_message(Some(&nearby)),
            r#"{"local":113,"players":[[7,-6175.5,2139.0,0.25]],"server":4,"type":"nearby"}"#
        );
        assert_eq!(super::nearby_message(None), r#"{"local":null,"players":[],"server":null,"type":"nearby"}"#);
    }

    #[test]
    fn finds_a_module_a_process_has_loaded() {
        use super::has_module;
        let me = std::process::id();
        assert!(has_module(me, &["NTDLL.dll"]));
        assert!(!has_module(me, &["core_ets2mp.dll"]));
        assert!(!has_module(0, &["ntdll.dll"]));
    }

    #[test]
    fn a_game_runs_while_its_process_does() {
        use super::is_running;
        assert!(!is_running(0));
        assert!(is_running(std::process::id()));
        // A game that crashed: its pid left behind, its process ended.
        let mut ended = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let pid = ended.id();
        ended.wait().unwrap();
        assert!(!is_running(pid));
    }

    #[test]
    fn a_game_is_alive_while_its_heartbeat_moves() {
        use std::time::{Duration, Instant};
        let start = Instant::now() + Duration::from_secs(60);
        let mut liveness = super::Liveness::default();
        // A heartbeat already there proves nothing (a crashed game leaves it behind).
        assert!(!liveness.update(500, start));
        assert!(!liveness.update(500, start + Duration::from_secs(1)));
        // Moving: alive.
        assert!(liveness.update(560, start + Duration::from_secs(2)));
        assert!(liveness.update(560, start + Duration::from_secs(4)));
        // Standing still past the timeout (the game crashed): gone.
        assert!(!liveness.update(560, start + Duration::from_secs(2) + super::GAME_TIMEOUT));
        // Moving again (a new game): alive.
        assert!(liveness.update(3, start + Duration::from_secs(20)));
    }

    #[test]
    fn passes_the_latest_open_request_on_once() {
        let request = super::OpenRequest::default();
        assert_eq!(request.take(), None);
        request.request(false);
        request.request(true);
        assert_eq!(request.take(), Some(true));
        assert_eq!(request.take(), None);
        request.request(false);
        assert_eq!(request.take(), Some(false));
        assert_eq!(super::westplay_message(true), r#"{"open":true,"type":"westplay"}"#);
    }

    #[test]
    fn passes_on_the_companions_sign_ins_once() {
        use super::{AccountAction, AccountRequests};
        let requests = AccountRequests::default();
        assert_eq!(requests.youtube.take(), None);
        requests.youtube.request(AccountAction::SignOut);
        requests.youtube.request(AccountAction::SignIn);
        requests.spotify.request(AccountAction::Check);
        assert_eq!(requests.youtube.take(), Some(AccountAction::SignIn));
        assert_eq!(requests.youtube.take(), None);
        assert_eq!(requests.spotify.take(), Some(AccountAction::Check));
        assert_eq!(requests.spotify.take(), None);
        // The companion hears whether YouTube is signed in, and nothing more of the account.
        let status = super::Status { youtube_signed_in: Some(true), youtube_signing_in: false, ..Default::default() };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!((json["youtubeSignedIn"].as_bool(), json["youtubeSigningIn"].as_bool()), (Some(true), Some(false)));
        let status = super::Status { spotify_signed_in: Some(false), spotify_signing_in: true, ..Default::default() };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!((json["spotifySignedIn"].as_bool(), json["spotifySigningIn"].as_bool()), (Some(false), Some(true)));
        let status =
            super::Status { apple_music_signed_in: Some(true), apple_music_signing_in: true, ..Default::default() };
        let json = serde_json::to_value(&status).unwrap();
        let apple_music = (json["appleMusicSignedIn"].as_bool(), json["appleMusicSigningIn"].as_bool());
        assert_eq!(apple_music, (Some(true), Some(true)));
        let mut status = super::Status { kugou_signed_in: Some(false), kugou_signing_in: true, ..Default::default() };
        status.web_logins.bilibili.signing_in = true;
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["kugouSignedIn"], false);
        assert_eq!(json["kugouSigningIn"], true);
        assert_eq!(json["webLogins"]["bilibili"]["signingIn"], true);
    }

    #[test]
    fn reports_whether_westplay_is_open_to_the_companion() {
        let status = super::Status { westplay_open: Some(false), ..Default::default() };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["westplayOpen"], serde_json::json!(false));
        let unknown = serde_json::to_value(super::Status::default()).unwrap();
        assert_eq!(unknown["westplayOpen"], serde_json::Value::Null);
    }

    #[test]
    fn tells_the_page_the_truck_strip_wallpaper_and_icons() {
        let mut settings = crate::settings::Settings::default();
        let message: serde_json::Value = serde_json::from_str(&settings_message(&settings)).unwrap();
        assert_eq!(
            message,
            serde_json::json!({
                "type": "settings",
                "truckStrip": "auto",
                "cluster": false,
                "refreshRate": "60",
                "wallpaper": null,
                "iconSet": null,
                "iconStyle": "auto",
                "equalizer": { "bass": 0, "mid": 0, "treble": 0 },
                "equalizerCustom": false,
                "spatial": true,
                "buildings": true,
                "roads": true,
                "language": null,
            })
        );
        settings.screen.truck_strip = crate::settings::TruckStrip::Off;
        settings.screen.cluster = true;
        settings.screen.refresh_rate = crate::settings::RefreshRate::Hz30;
        settings.sound.equalizer = crate::speakers::Equalizer { bass: -9, mid: 2, treble: 6 };
        settings.sound.spatial = false;
        settings.look.wallpaper = Some("custom:Dusk".into());
        settings.look.icon_set = Some("Retro".into());
        settings.language = crate::settings::LanguageCode::new("de_de");
        let message: serde_json::Value = serde_json::from_str(&settings_message(&settings)).unwrap();
        assert_eq!(message["truckStrip"], "off");
        assert_eq!(message["cluster"], true);
        // The screen's refresh rate, chosen in the cab's Settings › Display & Performance (60 Hz by default).
        assert_eq!(message["refreshRate"], "30");
        // And its performance mode, chosen there too (off by default).
        assert_eq!(message["language"], "de_de");
        assert_eq!(message["wallpaper"], "custom:Dusk");
        assert_eq!(message["iconSet"], "Retro");
        // Within the range, whatever the file says.
        assert_eq!(message["equalizer"], serde_json::json!({ "bass": -6, "mid": 2, "treble": 6 }));
        // The curve is kept whichever is chosen; what plays is it, with Custom only.
        assert_eq!(settings.sound.playing(), crate::speakers::Equalizer::default());
        settings.sound.custom = true;
        assert_eq!(settings.sound.playing(), crate::speakers::Equalizer { bass: -6, mid: 2, treble: 6 });
    }

    #[test]
    fn tells_the_page_the_players_wallpapers_and_icon_sets() {
        let customizations = crate::customize::Customizations {
            wallpapers: vec![crate::customize::Wallpaper {
                id: "custom:Dusk".into(),
                name: "Dusk".into(),
                dark: Some("wallpapers/Dusk.dark.jpg".into()),
                light: None,
            }],
            icon_sets: vec![crate::customize::IconSet {
                name: "Retro".into(),
                icons: [(
                    "youtubeMusic",
                    crate::customize::Icon { light: None, dark: Some("icons/Retro/youtube-music.dark.png".into()) },
                )]
                .into(),
            }],
        };
        let message: serde_json::Value = serde_json::from_str(&super::customize_list_message(&customizations)).unwrap();
        assert_eq!(
            message,
            serde_json::json!({
                "type": "customize",
                "wallpapers": [{ "id": "custom:Dusk", "name": "Dusk", "dark": "wallpapers/Dusk.dark.jpg", "light": null }],
                "iconSets": [{ "name": "Retro", "icons": { "youtubeMusic": { "light": null, "dark": "icons/Retro/youtube-music.dark.png" } } }],
            })
        );
    }

    #[test]
    fn player_messages_list_the_owned_garages_and_a_blocked_map() {
        let player = crate::player::Player {
            garages: westplay_mapdata::save::Garages {
                owned: ["calais".to_owned(), "dover".to_owned()].into(),
                headquarters: Some("calais".into()),
            },
            hvt_map: true,
            language: Some("tr_tr".into()),
            time_zones: true,
            mph: Some(true),
            // Nothing carried over from a previous game (the bus schedule and its stops come from the plugin).
            bus: None,
            stops: None,
        };
        assert_eq!(
            super::player_messages_for(&player),
            [
                r#"{"headquarters":"calais","owned":["calais","dover"],"type":"garages"}"#,
                r#"{"hvt":true,"language":"tr_tr","type":"mapBlock"}"#,
                r#"{"on":true,"type":"timeZones"}"#,
                r#"{"mph":true,"type":"units"}"#
            ]
        );
    }

    #[test]
    fn weather_messages_say_the_weather_there_is_and_coming() {
        use crate::weather::{Sky, Weather};
        let turning = Weather { change_in: Some(102), wetness: Some(0), ..Weather::sky(Sky::Clear, Sky::Rain) };
        let message: serde_json::Value = serde_json::from_str(&super::weather_message_for(Some(turning))).unwrap();
        assert_eq!(
            message,
            serde_json::json!({
                "type": "weather",
                "weather": { "now": "clear", "coming": "rain", "changeIn": 102, "wetness": 0 }
            })
        );
        let unknown: serde_json::Value =
            serde_json::from_str(&super::weather_message_for(Some(Weather::sky(Sky::Rain, Sky::Rain)))).unwrap();
        assert_eq!(unknown["weather"]["changeIn"], serde_json::Value::Null);
        assert_eq!(super::weather_message_for(None), r#"{"type":"weather","weather":null}"#);
    }

    #[test]
    fn route_messages_carry_the_nodes_and_the_progress() {
        use crate::route::{RouteNode, RouteUpdate};
        use westplay_mapdata::junctions::{CoachAnchor, Maneuver, Turn};
        use westplay_mapdata::lanes::{Lane, LaneDirection};
        let node = RouteNode { position: [1.0, 2.0], height: 3.0, forward: [0.0, -1.0], uid: 7, distance_left: 1500.0 };
        assert_eq!(
            super::route_message_for(&RouteUpdate::Route {
                id: 5,
                nodes: vec![node],
                waypoints: vec![],
                // PR #6's own field: the Coaches waypoints, none here.
                coach_stops: vec![],
                // The leg's share of the route's time, unknown without a road graph.
                leg_ratio: None,
            }),
            r#"{"activeEnd":null,"coachStops":[],"id":5,"legRatio":null,"nodes":[[1.0,2.0,0.0,-1.0,1500.0,3.0]],"type":"route"}"#
        );
        assert_eq!(super::route_message_for(&RouteUpdate::Next(3)), r#"{"next":3,"type":"routeNext"}"#);
        assert_eq!(
            super::route_message_for(&RouteUpdate::Paths {
                id: 5,
                paths: vec![(2, vec![[1.0, 2.0], [3.0, 4.0]])],
                maneuvers: vec![
                    (2, Maneuver { turn: Turn::Roundabout(3), angle: -89.6 }, vec![]),
                    (
                        7,
                        Maneuver { turn: Turn::ExitRight, angle: 17.2 },
                        vec![
                            Lane { directions: vec![LaneDirection::Straight], recommended: false },
                            Lane { directions: vec![LaneDirection::Straight, LaneDirection::Right], recommended: true },
                            Lane { directions: vec![LaneDirection::Right], recommended: true },
                        ],
                    ),
                ],
                shifts: vec![(3, 6.5)],
                coach_anchors: vec![CoachAnchor { node: 2, position: [3.0, 4.0], span: Some(2) }],
            }),
            r#"{"coachAnchors":[[2,[3.0,4.0],2]],"id":5,"maneuvers":[[2,"roundabout",-90.0,3],[7,"exit-right",17.0,null,[[["straight"],false],[["straight","right"],true],[["right"],true]]]],"paths":[[2,[[1.0,2.0],[3.0,4.0]]]],"shifts":[[3,6.5]],"type":"routePaths"}"#
        );
        assert_eq!(super::route_message_for(&RouteUpdate::None), r#"{"id":null,"nodes":null,"type":"route"}"#);
    }

    #[test]
    fn the_routes_offered_carry_what_the_game_route_is_drawn_from() {
        use crate::route::{OfferedWays, RouteUpdate};
        use westplay_mapdata::junctions::{Junction, Ways};
        let junction = Junction { span: 0, path: vec![[1.0, 2.0], [3.0, 4.0]], maneuver: None, lanes: vec![] };
        let ways = Ways {
            junctions: vec![junction],
            shifts: vec![(1, 6.504)],
            forward: vec![[0.0, -1.0], [1.0, 0.0]],
            ..Ways::default()
        };
        let route = OfferedWays { nodes: vec![[1.0, 2.0], [3.0, 4.0]], ways };
        assert_eq!(
            super::route_message_for(&RouteUpdate::Offered { id: 7, index: 1, route }),
            r#"{"id":7,"index":1,"nodes":[[1.0,2.0,0.0,-1.0],[3.0,4.0,1.0,0.0]],"paths":[[0,[[1.0,2.0],[3.0,4.0]]]],"shifts":[[1,6.5]],"type":"offeredWays"}"#
        );
    }

    #[test]
    fn native_welcome_follows_the_power_cycle_and_freezes_in_the_menu() {
        use super::{Duration, Instant, NativeWelcome, Telemetry};
        let start = Instant::now();
        let sample = |ms, electric_enabled, engine_enabled, paused| {
            (Telemetry { electric_enabled, engine_enabled, paused, ..Default::default() }, start + Duration::from_millis(ms))
        };
        let mut timer = NativeWelcome::default();
        let mut waiting = |ms, on, engine, paused, delay| {
            let (t, now) = sample(ms, on, engine, paused);
            timer.waiting(delay, &t, now)
        };
        assert!(!waiting(0, true, true, false, 3200)); // already powered
        assert!(waiting(10, false, false, false, 3200));
        assert!(waiting(20, true, false, false, 3200));
        assert!(waiting(3219, true, false, false, 3200));
        assert!(!waiting(3220, true, false, false, 3200));
        assert!(!waiting(3250, true, true, false, 3200));
        assert!(waiting(3300, false, false, false, 3200));
        assert!(waiting(3400, true, false, false, 3200));
        assert!(waiting(4400, true, true, false, 3200));
        assert!(waiting(4500, true, true, true, 3200));
        assert!(waiting(9000, true, true, false, 3200));
        assert!(waiting(11199, true, true, false, 3200));
        assert!(!waiting(11200, true, true, false, 3200));
        assert!(waiting(12000, false, false, false, 3200));
        assert!(waiting(12100, true, false, false, 3200));
        assert!(waiting(14500, false, false, false, 3200));
        assert!(waiting(14700, true, false, false, 3200));
        assert!(waiting(16600, true, false, false, 3200));
        assert!(!waiting(16700, true, false, false, 0)); // changed vehicle
        assert!(!waiting(17000, false, false, false, 0));
        assert!(!waiting(17050, true, false, false, 0));
    }

    #[test]
    fn only_ui_capabilities_and_selected_artwork_go_to_the_page() {
        let profiles = [("example.car".into(), westplay_setup::profiles::GpsReceiver {
            controllers: vec![[1301, 750]],
            mirrors: vec![],
            navigation: true,
            splash: "custom".into(),
            startup_delay_ms: 3200,
            logo: Some(b"abc".to_vec()),
        })].into();
        assert_eq!(
            super::receivers_message(&profiles),
            r#"{"receivers":{"example.car":{"logo":"YWJj","navigation":true,"splash":"custom"}},"type":"gpsReceivers"}"#
        );
    }

    #[test]
    fn screen_sessions_follow_real_vehicle_changes_only() {
        use super::vehicle_changed;
        use westplay_shared::{FixedStr, TruckInfo};
        let truck = |id, plate, country| TruckInfo {
            id: FixedStr::new(id),
            plate: FixedStr::new(plate),
            plate_country: FixedStr::new(country),
            ..Default::default()
        };
        let mut last = None;
        let first = truck("vehicle.test.car", "AB123", "de");
        assert!(!vehicle_changed(&mut last, first));
        assert!(!vehicle_changed(&mut last, TruckInfo { head: [1.0; 3], ..first }));
        assert!(!vehicle_changed(&mut last, TruckInfo::default()));
        assert!(!vehicle_changed(&mut last, truck("test.car", "", "")));
        assert!(!vehicle_changed(&mut last, truck("test.car", "AB123", "")));
        assert!(vehicle_changed(&mut last, truck("test.car", "AB123", "fr")));
        assert!(vehicle_changed(&mut last, truck("test.car", "XX456", "fr")));
        assert!(vehicle_changed(&mut last, truck("other.model", "", "")));
        assert!(!vehicle_changed(&mut last, truck("other.model", "XX456", "fr")));
        let json = serde_json::to_value(first).unwrap();
        assert!(json.get("plate").is_none() && json.get("plateCountry").is_none());
    }

    #[test]
    fn addresses_are_scoped_to_the_active_vehicle() {
        use westplay_shared::{FixedStr, TruckInfo, receiver::Receiver};
        let main = Receiver::new(3, 2, false).unwrap();
        let mirror = Receiver::new(3, 2, true).unwrap();
        let addon = Receiver::new(4, 5, true).unwrap();
        let entry = westplay_setup::profiles::GpsReceiver {
            controllers: vec![main.texture().into()],
            mirrors: vec![mirror.texture().into()],
            navigation: false,
            splash: "skip".into(),
            startup_delay_ms: 0,
            logo: None,
        };
        let profiles = [("example.car".into(), entry)].into();
        for id in ["vehicle.example.car", "example.car", "vehicle.other"] {
            let truck = TruckInfo { id: FixedStr::new(id), ..Default::default() };
            let registry = super::receiver_registry(&truck, &profiles, &[(addon.texture().into(), true)]);
            assert!(registry.applies_to(id));
            assert!(registry.contains(addon));
            assert!(registry.is_tablet(addon));
            assert!(!registry.is_tablet(mirror));
            assert_eq!(registry.managed(), id != "vehicle.other");
            assert_eq!(registry.contains(main), registry.managed());
            assert_eq!(registry.contains(mirror), registry.managed());
        }
    }

    #[test]
    fn screen_message_names_the_layout() {
        assert_eq!(screen_message(0, &[]), r#"{"layout":null,"type":"screen"}"#);
        assert_eq!(screen_message(1, &[]), r#"{"layout":"generic","type":"screen"}"#);
        assert_eq!(screen_message(22, &[]), r#"{"layout":"tablet","type":"screen"}"#);
        assert_eq!(screen_message(999, &[]), r#"{"layout":null,"type":"screen"}"#);
        for mirror in [false, true] {
            let (w, h) = westplay_shared::receiver::Receiver::new(1, 2, mirror).unwrap().texture();
            let layout = westplay_shared::screen_code(westplay_shared::screen_layout_for_texture(w, h).unwrap());
            assert_eq!(screen_message(layout, &[]), r#"{"layout":"adaptive","type":"screen"}"#);
            assert_eq!(screen_message(layout, &[([w, h], true)]), r#"{"layout":"adaptive","tablet":true,"type":"screen"}"#);
        }
    }
}
