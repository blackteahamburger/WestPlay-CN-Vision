//! WestPlay's settings: one store the app keeps on disk, read and changed by the companion window (and, later,
//! the in-cabin Settings app), applied live by the host.
//!
//! Saved as JSON with a version number (`settings.json` in the app's config folder). Loading is forgiving, so
//! the app always starts: unknown fields are ignored, a missing or invalid value takes its default, and an
//! unreadable file is set aside as `settings.json.bad`. Files from older versions are migrated in [`migrate`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use westplay_shared::{KEYBIND_COUNT, Keybind, keybind_value};

/// Version of the settings file format. Bump it, and teach [`migrate`] the step, when a setting's meaning
/// or shape changes (adding a setting needs neither: it takes its default).
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    #[serde(deserialize_with = "lenient")]
    pub interaction: InteractionSettings,
    #[serde(deserialize_with = "lenient")]
    pub keybinds: Keybinds,
    #[serde(deserialize_with = "lenient")]
    pub screen: ScreenSettings,
    #[serde(deserialize_with = "lenient")]
    pub look: LookSettings,
    #[serde(deserialize_with = "lenient")]
    pub graphics: GraphicsSettings,
    #[serde(deserialize_with = "lenient")]
    pub sound: SoundSettings,
    #[serde(deserialize_with = "lenient")]
    pub map: MapSettings,
    /// 主窗口怎么开、关掉之后还在不在（3.0 的「选项」页）：开机时不弹窗、最小化或关闭
    /// 之后留在托盘。两个都开就是「启动即进托盘」。
    #[serde(deserialize_with = "lenient")]
    pub window: WindowSettings,
    #[serde(deserialize_with = "lenient")]
    pub mobile_web_ui: bool,
    /// The language WestPlay speaks, in the cab and the companion (the companion's Setup page): one of the
    /// game's, by its code (`tr_tr`), or `None`: the game's own (owner 2026-11-03).
    #[serde(deserialize_with = "lenient")]
    pub language: Option<LanguageCode>,
}

/// One of the game's language codes, as its `config.cfg` writes them (`tr_tr`, `pt_br`): two letters, `_`, two.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct LanguageCode(String);

impl LanguageCode {
    pub fn new(code: &str) -> Option<Self> {
        let bytes = code.as_bytes();
        let letters = |part: &[u8]| part.iter().all(u8::is_ascii_lowercase);
        (bytes.len() == 5 && bytes[2] == b'_' && letters(&bytes[..2]) && letters(&bytes[3..]))
            .then(|| Self(code.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for LanguageCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = String::deserialize(deserializer)?;
        Self::new(&code).ok_or_else(|| serde::de::Error::custom(format!("not a language: {code}")))
    }
}

/// 主窗口怎么开：开机时是否直接显示，最小化/关闭之后是否留在托盘。
///
/// 3.0 的「选项」页要用它（`settings.window.startMinimised` / `settings.window.tray`）：
/// 少了这个字段，那个页面读到 `undefined` 就整页崩掉（一点「选项」就黑屏）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowSettings {
    /// 开机时不弹主窗口，直接进任务栏（与 `tray` 同开则直接进托盘）。
    pub start_minimised: bool,
    /// 最小化或关闭主窗口之后仍留在托盘里运行；托盘图标可以再叫回来或退出。
    pub tray: bool,
}

/// The cab's map (the companion's Map page): whether its buildings rise from it, and its bridges and ramps; and
/// how the maps are prepared.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MapSettings {
    pub buildings: bool,
    pub roads: bool,
    /// Prepare Maps Faster: a build on every processor thread, drawing more at once while it has taken less than
    /// four fifths of the PC's memory (`westplay_mapdata::threads::FULL_SHARE`), for PCs with plenty of both
    /// (owner 2026-11-06). Off: half the processor, the memory kept low.
    pub fast: bool,
}

impl Default for MapSettings {
    fn default() -> Self {
        Self { buildings: true, roads: true, fast: false }
    }
}

/// The sound the players play: its tone (the cab's Settings › Equalizer), the same in every truck, and whether
/// it comes from the truck's own speakers, each placed where it sits in the cab (the cab's Settings › Sound). As
/// iOS's AirPods have it (owner 2026-10-22): Recommended, the speakers as tuned, or Custom, the player's own
/// curve (kept while Recommended plays).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundSettings {
    /// The player's own curve.
    #[serde(deserialize_with = "lenient")]
    pub equalizer: crate::speakers::Equalizer,
    /// Custom chosen: the curve plays (otherwise flat).
    #[serde(deserialize_with = "lenient")]
    pub custom: bool,
    /// Which of a coach's speakers play (owner 2026-11-13): the driver's round the seat, or the
    /// passengers' along the aisle (as real coaches have a cockpit system and a passengers' one).
    #[serde(default)]
    pub coach: CoachSpeakers,
    /// The truck's own speakers, placed in its cab. Off, no speakers are told to the players and the sound
    /// plays as it is (stereo), through the tone and the cab's walls alone.
    #[serde(deserialize_with = "lenient_on")]
    pub spatial: bool,
}


/// Which of a coach's speakers play (owner 2026-11-13: a setting of the companion's, not the cab's, as real coaches
/// have a cockpit system and a passengers' one): the driver's, round the seat, or the passengers', every overhead unit
/// along the aisle heard from the seat (up to 28 at once: a weak processor feels it, the companion says so).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoachSpeakers {
    #[default]
    Driver,
    Passengers,
}

impl Default for SoundSettings {
    /// The speakers on: what every version before this setting did, so a file written by one of them keeps
    /// sounding the same.
    fn default() -> Self {
        Self {
            equalizer: crate::speakers::Equalizer::default(),
            custom: false,
            coach: CoachSpeakers::Driver,
            spatial: true,
        }
    }
}

impl SoundSettings {
    /// The tone the players play: the curve if Custom is chosen, flat if Recommended.
    pub fn playing(&self) -> crate::speakers::Equalizer {
        if self.custom { self.equalizer.clamped() } else { crate::speakers::Equalizer::default() }
    }
}

/// Which GPU the cab is drawn on (the companion's Truck Screen): one the player chose, by its id
/// (`graphics::Adapter::id`), or (`None`) the one WestPlay picks. A chosen GPU that's gone (an external one
/// unplugged) leaves WestPlay picking.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GraphicsSettings {
    #[serde(deserialize_with = "lenient")]
    pub gpu: Option<String>,
    /// 车机屏幕画多少帧（3.0 的「卡车屏幕」页，`30` / `60` / `display`）。
    /// 3.0 的主窗口读它，少了这个字段那一页会崩。
    #[serde(deserialize_with = "lenient")]
    pub frame_rate: FrameRate,
}

/// 车机屏幕画的帧率：3.0 那边叫 `30` / `60` / `display`，和 [`RefreshRate`] 一一对应
/// （3.0.0-beta.1 的方案，2026-11-28 起照它的意思办）：`display` 是「显示器刷新率」，
/// 页面画多快就交多快，不再按 60 压。
///
/// 3.0 的界面写的是 `graphics.frameRate`，车的设置页写的是 `screen.refreshRate`；
/// 两边指的同一件事，所以写这个字段时一并写 [`ScreenSettings::refresh_rate`]
/// （见 `lib.rs` 的 `Settings` 更新处）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    /// 每秒 30 帧。
    #[serde(rename = "30")]
    Fps30,
    /// 每秒 60 帧：默认。
    #[default]
    #[serde(rename = "60")]
    Fps60,
    /// 显示器刷新率（3.0 的「跟随显示器」）：页面画的每一帧都交给游戏。
    #[serde(rename = "display")]
    Display,
}

impl From<FrameRate> for RefreshRate {
    fn from(rate: FrameRate) -> Self {
        match rate {
            FrameRate::Fps30 => RefreshRate::Hz30,
            FrameRate::Fps60 => RefreshRate::Hz60,
            FrameRate::Display => RefreshRate::Display,
        }
    }
}

impl From<RefreshRate> for FrameRate {
    fn from(rate: RefreshRate) -> Self {
        match rate {
            RefreshRate::Hz30 => FrameRate::Fps30,
            RefreshRate::Hz60 => FrameRate::Fps60,
            RefreshRate::Display => FrameRate::Display,
        }
    }
}

/// How the screen looks: its wallpaper (chosen in the cab's Settings or the companion's Customize) and its
/// icons (the companion's Customize).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LookSettings {
    /// A wallpaper's id: one of WestPlay's (`plain`) or the player's (`custom:…`, `customize`). None:
    /// the cabin page's own default.
    #[serde(deserialize_with = "lenient")]
    pub wallpaper: Option<String>,
    /// One of the player's icon sets, by name. None: WestPlay's own icons.
    #[serde(deserialize_with = "lenient")]
    pub icon_set: Option<String>,
    /// Light or dark icons, or (`auto`) as the screen is.
    #[serde(deserialize_with = "lenient")]
    pub icon_style: IconStyle,
}

/// Which of an icon's looks the screen shows: as the screen is (light or dark), or always one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IconStyle {
    #[default]
    Auto,
    Light,
    Dark,
}

/// Using the truck screen: hold the interaction key (or press it, toggled), and the mouse moves a cursor on
/// the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InteractionSettings {
    #[serde(deserialize_with = "lenient")]
    pub key: KeyCode,
    #[serde(deserialize_with = "lenient")]
    pub mode: InteractionMode,
    #[serde(deserialize_with = "lenient")]
    pub sensitivity: Sensitivity,
}

/// How the interaction key is used: held while using the screen, or pressed once to start and again to stop
/// (owner 2026-10-21: a player's suggestion, a switch in the companion).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InteractionMode {
    #[default]
    Hold,
    Toggle,
}

/// A key of the keyboard or a button of the mouse, as Windows numbers it (its virtual-key code: 0x05 the
/// mouse's back button, 0x31 the 1 key, 0xA4 Left Alt). Every keybind is any of them (owner 2026-10-21); the
/// first versions offered four, by name, which still read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(into = "u32")]
pub struct KeyCode(u32);

impl KeyCode {
    /// Left Alt: free in the game's default controls and comfortable to hold while driving. (Not Right Alt:
    /// on many layouts, Turkish among them, it is AltGr, which also sends a Ctrl press, a gearbox key for
    /// many players.)
    pub const LEFT_ALT: Self = Self(0xa4);

    /// A virtual-key code, if it's one (1 to 254).
    pub fn new(code: u32) -> Option<Self> {
        (1..=0xfe).contains(&code).then_some(Self(code))
    }

    /// The Windows virtual-key code the plugin checks.
    pub fn virtual_key(self) -> u32 {
        self.0
    }

    /// A keyboard key's name as Windows gives it for the player's keyboard ("Right Ctrl", "Num 4", "Q"):
    /// the companion's keybinds. `None` for a mouse button, or a key Windows has no name for.
    pub fn name(code: u32) -> Option<String> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyNameTextW, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
        // SAFETY: plain queries; the buffer is a local the call writes within its length.
        unsafe {
            // The scan code, 0xE0xx for an extended key (right Ctrl and Alt, the arrows, Insert...).
            let scancode = MapVirtualKeyW(code, MAPVK_VK_TO_VSC_EX);
            if scancode == 0 {
                return None;
            }
            let extended = i32::from(scancode & 0xff00 == 0xe000);
            let lparam = ((scancode & 0xff) as i32) << 16 | extended << 24;
            let mut name = [0u16; 64];
            let length = usize::try_from(GetKeyNameTextW(lparam, &mut name)).ok().filter(|&n| n > 0)?;
            Some(String::from_utf16_lossy(&name[..length]))
        }
    }

    /// The four keys the first versions offered, by the names they saved.
    fn named(name: &str) -> Option<Self> {
        Some(Self(match name {
            "leftAlt" => 0xa4,
            "rightCtrl" => 0xa3,
            "mouseBack" => 0x05,
            "mouseForward" => 0x06,
            _ => return None,
        }))
    }
}

impl Default for KeyCode {
    fn default() -> Self {
        Self::LEFT_ALT
    }
}

impl From<KeyCode> for u32 {
    fn from(key: KeyCode) -> Self {
        key.0
    }
}

impl<'de> Deserialize<'de> for KeyCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let key = match &value {
            serde_json::Value::Number(code) => code.as_u64().and_then(|code| Self::new(u32::try_from(code).ok()?)),
            serde_json::Value::String(name) => Self::named(name),
            _ => None,
        };
        key.ok_or_else(|| serde::de::Error::custom(format!("not a key: {value}")))
    }
}

/// The keys for what WestPlay does from the game (owner 2026-10-21: every keybind customizable in the
/// companion): the playing app's volume up and down a step, and play or pause it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Keybinds {
    pub volume_up: Binding,
    pub volume_down: Binding,
    pub play_pause: Binding,
    pub brightness_down: Binding,
    pub brightness_up: Binding,
}

impl<'de> Deserialize<'de> for Keybinds {
    /// Each binding read on its own, one that doesn't fit falling back to its own default (as `lenient`, but
    /// a binding has no default of its own: each keybind's is another key).
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let file = serde_json::Value::deserialize(deserializer)?;
        let defaults = Self::default();
        let binding = |name: &str, default: Binding| {
            file.get(name).and_then(|value| Binding::deserialize(value).ok()).unwrap_or(default)
        };
        Ok(Self {
            volume_up: binding("volumeUp", defaults.volume_up),
            volume_down: binding("volumeDown", defaults.volume_down),
            play_pause: binding("playPause", defaults.play_pause),
            brightness_down: binding("brightnessDown", defaults.brightness_down),
            brightness_up: binding("brightnessUp", defaults.brightness_up),
        })
    }
}

impl Default for Keybinds {
    /// The interaction key with 1, 2 and 3 (as promised to the players who asked: Alt+1, Alt+2, Alt+3), in a
    /// row as on a stereo (owner 2026-10-21): volume down, play/pause between, volume up.
    fn default() -> Self {
        let with_key = |code| Binding { key: KeyCode(code), with_interaction_key: true };
        Self {
            volume_down: with_key(0x31),
            play_pause: with_key(0x32),
            volume_up: with_key(0x33),
            brightness_down: with_key(0x34),
            brightness_up: with_key(0x35),
        }
    }
}

impl Keybinds {
    /// Each keybind as the bridge carries it ([`westplay_shared::keybind_value`]), in [`Keybind::ALL`]'s order.
    pub fn bridge_values(&self) -> [u32; KEYBIND_COUNT] {
        let values = Keybind::ALL.map(|keybind| {
            let binding = match keybind {
                Keybind::VolumeUp => self.volume_up,
                Keybind::VolumeDown => self.volume_down,
                Keybind::PlayPause => self.play_pause,
                Keybind::BrightnessDown => self.brightness_down,
                Keybind::BrightnessUp => self.brightness_up,
            };
            keybind_value(binding.key.virtual_key(), binding.with_interaction_key)
        });
        // A key an earlier bind has already takes (a player's own Alt+4 for a volume key, from before the
        // brightness keys) leaves this one unbound: one key, one action (upstream's rule).
        std::array::from_fn(|i| if values[..i].contains(&values[i]) { 0 } else { values[i] })
    }
}

/// A key for one of WestPlay's actions, pressed alone or while holding the interaction key (while using the
/// screen, toggled).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub key: KeyCode,
    pub with_interaction_key: bool,
}

/// How WestPlay sits on the truck's screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScreenSettings {
    #[serde(deserialize_with = "lenient")]
    pub truck_strip: TruckStrip,
    /// How often WestPlay hands the game a new frame (Settings › Display & Performance › Screen Refresh Rate).
    #[serde(deserialize_with = "lenient")]
    pub refresh_rate: RefreshRate,
    /// Show WestPlay on a fitted tablet and leave the vehicle's own screen clear.
    /// Otherwise prefer the vehicle screen and leave the tablet blank when both are available.
    #[serde(deserialize_with = "lenient")]
    pub tablet_first: bool,
    /// Whether WestPlay draws its page on the truck's instrument cluster (off until the player turns it on): on,
    /// the digital clusters' displays show WestPlay's read-only page; off, the game's own cluster as it is.
    #[serde(deserialize_with = "lenient")]
    pub cluster: bool,
}

/// The screen's refresh rate: how often WestPlay's screen is redrawn for the game (Settings › Display &
/// Performance › Screen Refresh Rate). 60 Hz as the game's own screens are; 30 Hz to lighten the load on a
/// lesser machine (the owner's ask, 2026-10-31); or the display's own rate, where every frame the page draws
/// is handed to the game (3.0.0-beta.1's scheme, taken over 2026-11-28). It is what `capture` publishes at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefreshRate {
    #[default]
    #[serde(rename = "60")]
    Hz60,
    #[serde(rename = "30")]
    Hz30,
    /// 显示器刷新率：页面画多快就交多快 (`hz()` returns 0, which `capture` reads as "no waiting").
    #[serde(rename = "display")]
    Display,
}

impl RefreshRate {
    /// Frames a second it publishes (`capture::interval_for`); 0: every frame the page draws, no interval.
    pub fn hz(self) -> u32 {
        match self {
            Self::Hz60 => 60,
            Self::Hz30 => 30,
            Self::Display => 0,
        }
    }
}

/// The truck's own strip beside WestPlay (the Scania Smart Dash's, the DAF's status bar): kept where the
/// truck has one, or WestPlay takes the whole screen. The cabin page applies it (`oemMode` there), and its
/// Settings can change it (Appearance › Vehicle Bar), as the companion's Controls can.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TruckStrip {
    #[default]
    Auto,
    Off,
}

/// How fast the cursor moves: a multiplier on its whole speed curve. Always within [`Self::MIN`] and
/// [`Self::MAX`]: values from a file or the companion window are corrected on the way in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "f32", into = "f32")]
pub struct Sensitivity(f32);

impl Sensitivity {
    pub const MIN: f32 = 0.5;
    pub const MAX: f32 = 3.0;

    /// Out-of-range values are clamped; anything that isn't a number is the default.
    pub fn new(value: f32) -> Self {
        if value.is_finite() { Self(value.clamp(Self::MIN, Self::MAX)) } else { Self::default() }
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

impl From<f32> for Sensitivity {
    fn from(value: f32) -> Self {
        Self::new(value)
    }
}

impl From<Sensitivity> for f32 {
    fn from(sensitivity: Sensitivity) -> Self {
        sensitivity.0
    }
}

impl Default for Sensitivity {
    fn default() -> Self {
        Self(1.0)
    }
}

/// Deserializes a field, falling back to its default when the stored value doesn't fit (a typo, or a value
/// a newer version of WestPlay wrote), instead of failing the whole file.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(deserializer: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// [`lenient`] for a flag whose default is on: a value that doesn't fit falls back to `true`, not to the `false`
/// a `bool` defaults to. Without it, one bad byte in the file would silently take the truck's speakers away.
fn lenient_on<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(bool::deserialize(value).unwrap_or(true))
}

/// The file's content: the version, then the settings.
#[derive(Serialize)]
struct FileContent<'a> {
    version: u32,
    #[serde(flatten)]
    settings: &'a Settings,
}

/// Brings settings written by an older version up to [`SETTINGS_VERSION`].
fn migrate(mut file: serde_json::Value, version: u32) -> serde_json::Value {
    // 2: the interaction key a virtual-key code (any key), not one of four names.
    if version < 2
        && let Some(key) = file.pointer_mut("/interaction/key")
        && let Some(named) = key.as_str().and_then(KeyCode::named)
    {
        *key = serde_json::Value::from(named.virtual_key());
    }
    // 车机屏幕的帧率和 3.0 的「卡车屏幕」页共用一档（`screen.refreshRate` / `graphics.frameRate`）：
    // 旧文件只有前者，补上后者，免得默认的 60 把这台机器的 30 覆盖掉。
    if file.pointer("/graphics/frameRate").is_none()
        && let Some(rate) = file
            .pointer("/screen/refreshRate")
            .and_then(serde_json::Value::as_str)
            .filter(|rate| matches!(*rate, "30" | "60" | "display"))
            .map(str::to_owned)
        && let Some(object) = file.as_object_mut()
    {
        let graphics = object.entry("graphics").or_insert_with(|| serde_json::Value::Object(Default::default()));
        if let Some(graphics) = graphics.as_object_mut() {
            graphics.insert("frameRate".into(), serde_json::Value::from(rate));
        }
    }
    file
}

/// Reads settings from the JSON of a settings file.
pub fn parse(json: &str) -> Result<Settings, serde_json::Error> {
    let file: serde_json::Value = serde_json::from_str(json)?;
    let version = file.get("version").and_then(serde_json::Value::as_u64).unwrap_or(0) as u32;
    let settings: Settings = serde_json::from_value(migrate(file, version))?;
    Ok(aligned(settings))
}

/// The two fields that hold the screen's frame rate made to agree: `graphics.frameRate` is what 3.0's
/// 「卡车屏幕」页 writes, `screen.refreshRate` what the cab's own Settings writes, and the capture reads
/// the latter. A page that wrote only the former would otherwise change nothing, so the latter follows it.
pub fn aligned(mut settings: Settings) -> Settings {
    let rate = RefreshRate::from(settings.graphics.frame_rate);
    settings.screen.refresh_rate = rate;
    settings
}

pub fn to_json(settings: &Settings) -> String {
    let content = FileContent { version: SETTINGS_VERSION, settings };
    serde_json::to_string_pretty(&content).expect("settings always serialize")
}

/// The settings file on disk.
pub struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    pub fn in_dir(dir: &Path) -> Self {
        Self { path: dir.join("settings.json") }
    }

    /// The saved settings, or the defaults when there are none. A file that can't be read is set aside.
    pub fn load(&self) -> Settings {
        let json = match std::fs::read_to_string(&self.path) {
            Ok(json) => json,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Settings::default(),
            Err(e) => {
                log!("cannot read {}: {e}", self.path.display());
                return Settings::default();
            }
        };
        parse(&json).unwrap_or_else(|e| {
            let aside = self.path.with_extension("json.bad");
            log!("{} is not valid ({e}); moved to {}", self.path.display(), aside.display());
            let _ = std::fs::rename(&self.path, aside);
            Settings::default()
        })
    }

    /// Writes the settings; a crash midway leaves the previous file intact.
    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let partial = self.path.with_extension("json.partial");
        std::fs::write(&partial, to_json(settings))?;
        std::fs::rename(partial, &self.path)
    }
}

/// The current settings, shared between the app (which changes them) and the host thread (which applies
/// them). The generation tells the host something changed.
#[derive(Default)]
pub struct SharedSettings {
    current: RwLock<Settings>,
    generation: AtomicU64,
}

impl SharedSettings {
    pub fn new(settings: Settings) -> Self {
        Self { current: RwLock::new(settings), generation: AtomicU64::new(1) }
    }

    pub fn get(&self) -> Settings {
        self.current.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, settings: Settings) {
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = settings;
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Changes whenever the settings do.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mobile_webui_is_opt_in_and_persists() {
        assert!(!super::parse("{}").unwrap().mobile_web_ui);
        assert!(!super::parse(r#"{"mobileWebUi":"true"}"#).unwrap().mobile_web_ui);
        let enabled = super::Settings { mobile_web_ui: true, ..Default::default() };
        assert!(super::parse(&super::to_json(&enabled)).unwrap().mobile_web_ui);
    }

    use super::*;

    #[test]
    fn keys_have_windows_names_and_mouse_buttons_none() {
        // The names are the keyboard layout's, so only that there's one.
        assert!(KeyCode::name(0x31).is_some_and(|name| !name.is_empty()));
        assert!(KeyCode::name(0xa3).is_some());
        assert_eq!(KeyCode::name(0x05), None);
    }

    #[test]
    fn round_trips_through_the_file_format() {
        let settings = Settings {
            interaction: InteractionSettings {
                key: KeyCode::new(0x05).unwrap(),
                mode: InteractionMode::Toggle,
                sensitivity: Sensitivity::new(1.6),
            },
            keybinds: Keybinds {
                volume_up: Binding { key: KeyCode::new(0x6b).unwrap(), with_interaction_key: false },
                ..Keybinds::default()
            },
            screen: ScreenSettings {
                truck_strip: TruckStrip::Off,
                refresh_rate: RefreshRate::Hz30,
                tablet_first: true,
                cluster: false,
            },
            look: LookSettings {
                wallpaper: Some("custom:Dusk".into()),
                icon_set: Some("Retro".into()),
                icon_style: IconStyle::Dark,
            },
            graphics: GraphicsSettings {
                gpu: Some("10de:2702:00000000:161".into()),
                frame_rate: FrameRate::Fps30,
            },
            sound: SoundSettings {
                equalizer: crate::speakers::Equalizer { bass: -3, mid: 1, treble: 2 },
                custom: true,
                spatial: false,
                coach: CoachSpeakers::Driver,
            },
            map: MapSettings { buildings: false, roads: false, fast: true },
            window: WindowSettings { start_minimised: true, tray: true },
            mobile_web_ui: true,
            language: LanguageCode::new("pt_br"),
        };
        let json = to_json(&settings);
        assert!(json.contains("\"coach\": \"driver\""), "{json}");
        assert!(json.contains("\"version\": 2"), "{json}");
        assert!(json.contains("\"key\": 5"), "{json}");
        assert!(json.contains("\"mode\": \"toggle\""), "{json}");
        assert!(json.contains("\"truckStrip\": \"off\""), "{json}");
        assert!(json.contains("\"refreshRate\": \"30\""), "{json}");
        assert!(json.contains("\"tabletFirst\": true"), "{json}");
        assert!(json.contains("\"frameRate\": \"30\""), "{json}");
        assert!(json.contains("\"startMinimised\": true"), "{json}");
        assert!(json.contains("\"tray\": true"), "{json}");
        assert!(json.contains("\"spatial\": false"), "{json}");
        assert!(json.contains("\"language\": \"pt_br\""), "{json}");
        assert_eq!(parse(&json).unwrap(), settings);
    }

    #[test]
    fn missing_settings_take_their_defaults() {
        assert_eq!(parse(r#"{"version": 1}"#).unwrap(), Settings::default());
        let partial = parse(r#"{"version": 1, "interaction": {"sensitivity": 2.0}}"#).unwrap();
        assert_eq!(partial.interaction.key, KeyCode::LEFT_ALT);
        assert_eq!(partial.interaction.mode, InteractionMode::Hold);
        assert_eq!(partial.interaction.sensitivity.get(), 2.0);
        // From before the keybinds: the interaction key with 1 (down), 2 (play/pause) and 3 (up).
        assert_eq!(partial.keybinds, Keybinds::default());
        let with_key = |code| Binding { key: KeyCode::new(code).unwrap(), with_interaction_key: true };
        assert_eq!(
            [partial.keybinds.volume_down, partial.keybinds.play_pause, partial.keybinds.volume_up],
            [with_key(0x31), with_key(0x32), with_key(0x33)]
        );
        // Files from before the truck strip was a setting keep it on Auto.
        assert_eq!(partial.screen.truck_strip, TruckStrip::Auto);
        // And before the screen's refresh rate was: 60 Hz, as WestPlay's screen always was.
        assert_eq!(partial.screen.refresh_rate, RefreshRate::Hz60);
        // From before the speakers could be turned off: on, as every truck sounded before.
        assert!(partial.sound.spatial);
        // A value that doesn't fit is on too, not off: one bad byte mustn't take the speakers away.
        assert!(parse(r#"{"version": 1, "sound": {"spatial": "maybe"}}"#).unwrap().sound.spatial);
        assert!(parse(r#"{"version": 1, "sound": {"spatial": null}}"#).unwrap().sound.spatial);
        assert_eq!(partial.screen.refresh_rate.hz(), 60);
        // And before the performance mode was: off (every effect it gives up is on).
        // And from before the display's priority was: the truck's own screen first, as it always was.
        assert!(!partial.screen.tablet_first);
        // And from before the GPU was: WestPlay picks it.
        assert_eq!(partial.graphics.gpu, None);
        // And from before the map's buildings and roads could be switched: they stay on.
        assert!(partial.map.buildings && partial.map.roads);
        // And from before the language could be chosen: the game's.
        assert_eq!(partial.language, None);
    }

    #[test]
    fn a_language_is_one_of_the_games_codes_or_the_games_own() {
        assert_eq!(parse(r#"{"language": "de_de"}"#).unwrap().language, LanguageCode::new("de_de"));
        for bad in [r#""de""#, r#""DE_DE""#, r#""de-de""#, r#""de_de&x""#, "7", "null"] {
            let settings = parse(&format!(r#"{{"language": {bad}, "map": {{"roads": false}}}}"#)).unwrap();
            assert_eq!(settings.language, None, "{bad}");
            assert!(!settings.map.roads, "{bad}");
        }
    }

    #[test]
    fn a_bad_value_falls_back_to_its_default_without_losing_the_others() {
        let settings = parse(r#"{"version": 1, "interaction": {"key": "capsLock", "sensitivity": 2.0}}"#).unwrap();
        assert_eq!(settings.interaction.key, KeyCode::LEFT_ALT);
        assert_eq!(settings.interaction.sensitivity.get(), 2.0);
        let settings = parse(r#"{"interaction": {"key": "rightCtrl", "sensitivity": "fast"}}"#).unwrap();
        assert_eq!(settings.interaction.key.virtual_key(), 0xa3);
        assert_eq!(settings.interaction.sensitivity, Sensitivity::default());
        let settings = parse(r#"{"screen": {"truckStrip": "sideways"}, "interaction": {"key": "rightCtrl"}}"#).unwrap();
        assert_eq!(settings.screen.truck_strip, TruckStrip::Auto);
        assert_eq!(settings.interaction.key.virtual_key(), 0xa3);
        // A refresh rate WestPlay doesn't offer is the standard one, not a broken file.
        let settings = parse(r#"{"screen": {"refreshRate": "144"}}"#).unwrap();
        assert_eq!(settings.screen.refresh_rate, RefreshRate::Hz60);
        let settings = parse(r#"{"screen": {"refreshRate": "30"}}"#).unwrap();
        assert_eq!(settings.screen.refresh_rate.hz(), 30);
        // A key no keyboard has, and a binding missing its key: their defaults.
        let settings =
            parse(r#"{"version": 2, "interaction": {"key": 999}, "keybinds": {"volumeUp": {"key": 300}}}"#).unwrap();
        assert_eq!(settings.interaction.key, KeyCode::LEFT_ALT);
        assert_eq!(settings.keybinds.volume_up, Keybinds::default().volume_up);
        // Each broken binding its own default, never another keybind's key.
        let settings = parse(
            r#"{"version": 2, "keybinds": {"volumeDown": {"key": 300}, "playPause": "f9", "volumeUp": {"key": 107, "withInteractionKey": false}}}"#,
        )
        .unwrap();
        let defaults = Keybinds::default();
        assert_eq!(settings.keybinds.volume_down, defaults.volume_down);
        assert_eq!(settings.keybinds.play_pause, defaults.play_pause);
        assert_eq!(
            settings.keybinds.volume_up,
            Binding { key: KeyCode::new(107).unwrap(), with_interaction_key: false }
        );
        // Not an object at all: every default.
        assert_eq!(parse(r#"{"version": 2, "keybinds": 4}"#).unwrap().keybinds, defaults);
    }

    #[test]
    fn a_keybind_pressed_as_one_before_it_is_left_unbound() {
        let with_key = |code| keybind_value(code, true);
        let defaults = Keybinds::default();
        // Volume up, Volume down, Play/Pause, Brightness down, Brightness up, as the bridge orders them.
        assert_eq!(
            defaults.bridge_values(),
            [with_key(0x33), with_key(0x31), with_key(0x32), with_key(0x34), with_key(0x35)]
        );
        // A player's own Alt+4 for Volume up (from before the brightness keys): theirs keeps it.
        let own = Binding { key: KeyCode::new(0x34).unwrap(), with_interaction_key: true };
        let keybinds = Keybinds { volume_up: own, ..defaults };
        assert_eq!(keybinds.bridge_values(), [with_key(0x34), with_key(0x31), with_key(0x32), 0, with_key(0x35)]);
        // 4 alone is another keybind than Alt+4.
        let alone = Binding { key: KeyCode::new(0x34).unwrap(), with_interaction_key: false };
        let keybinds = Keybinds { volume_up: alone, ..defaults };
        assert_eq!(keybinds.bridge_values()[3], with_key(0x34));
    }

    #[test]
    fn the_first_versions_keys_by_name_become_their_codes() {
        for (name, code) in [("leftAlt", 0xa4), ("rightCtrl", 0xa3), ("mouseBack", 0x05), ("mouseForward", 0x06)] {
            let json = format!(r#"{{"version": 1, "interaction": {{"key": "{name}"}}}}"#);
            assert_eq!(parse(&json).unwrap().interaction.key.virtual_key(), code, "{name}");
        }
        // Any key now, by its code.
        let settings = parse(r#"{"version": 2, "interaction": {"key": 192, "mode": "toggle"}}"#).unwrap();
        assert_eq!(settings.interaction.key.virtual_key(), 192);
        assert_eq!(settings.interaction.mode, InteractionMode::Toggle);
    }

    #[test]
    fn sensitivity_stays_in_range() {
        assert_eq!(Sensitivity::new(10.0).get(), Sensitivity::MAX);
        assert_eq!(Sensitivity::new(0.0).get(), Sensitivity::MIN);
        assert_eq!(Sensitivity::new(f32::NAN), Sensitivity::default());
        let stored = parse(r#"{"interaction": {"sensitivity": 99}}"#).unwrap();
        assert_eq!(stored.interaction.sensitivity.get(), Sensitivity::MAX);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        assert_eq!(parse(r#"{"version": 9, "futureThing": [1, 2]}"#).unwrap(), Settings::default());
    }

    #[test]
    fn the_screens_rate_is_one_setting_in_two_fields() {
        // 旧文件只有车的设置页那一份：3.0 的那份补上，不会退回默认的 60。
        let legacy = parse(r#"{"version": 1, "screen": {"refreshRate": "30"}}"#).unwrap();
        assert_eq!(legacy.screen.refresh_rate, RefreshRate::Hz30);
        assert_eq!(legacy.graphics.frame_rate, FrameRate::Fps30);

        // 3.0 的「卡车屏幕」页写的那一份是这里读的：车那一份跟着走。
        let written = parse(r#"{"screen": {"refreshRate": "30"}, "graphics": {"frameRate": "display"}}"#).unwrap();
        assert_eq!(written.screen.refresh_rate, RefreshRate::Display);
        assert_eq!(written.screen.refresh_rate.hz(), 0);
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("westplay-settings-test-{}", std::process::id()));
        let file = SettingsFile::in_dir(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
        assert_eq!(file.load(), Settings::default());
        assert!(dir.join("settings.json.bad").exists());

        let settings = Settings {
            interaction: InteractionSettings {
                key: KeyCode::new(0xa3).unwrap(),
                sensitivity: Sensitivity::new(2.0),
                ..InteractionSettings::default()
            },
            ..Settings::default()
        };
        file.save(&settings).unwrap();
        assert_eq!(file.load(), settings);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shared_settings_count_changes() {
        let shared = SharedSettings::new(Settings::default());
        let before = shared.generation();
        let mut changed = Settings::default();
        changed.interaction.key = KeyCode::new(0x06).unwrap();
        shared.set(changed.clone());
        assert_ne!(shared.generation(), before);
        assert_eq!(shared.get(), changed);
    }
}
