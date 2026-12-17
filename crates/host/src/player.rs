//! What WestPlay takes from the player's game files, watched while it runs: from the newest save of the
//! profile the game has selected (or the save it last wrote: `westplay_mapdata::save`), the garages they own; from that save's profile, the mods they play
//! with (a map WestPlay doesn't allow) and its time zones option (the profile's `config.cfg`); from the
//! game's config, its language. The game saves often (autosaves as the player drives), so a garage bought
//! shows as theirs on the map soon after. Read off the host's own thread (decrypting and reading a save
//! takes a moment), and only when a newer save appears or the profile's options are saved. For a truck whose
//! speakers come with its parts, the speakers of the parts the save has on it (fitted.rs), found again when the
//! truck or its parts change.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use westplay_mapdata::locale;
use westplay_mapdata::save::{self, BusSchedule, Garages};
use westplay_mapdata::stops::StopNames;
use westplay_setup::game::Kind;
use westplay_setup::profiles::{self, find_mod, is_hvt_map};
use westplay_setup::{game, places};
use westplay_shared::{BridgeMapping, TruckInfo};

use crate::fitted::{self, SavedTruck};
use crate::speakers::{self, Speaker};

/// How often to look for a newer save.
const CHECK_EVERY: Duration = Duration::from_secs(10);

/// What each newer save says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub garages: Garages,
    /// The player's profile plays on a map by HVT (Heavy Vehicles Turkey), which WestPlay doesn't allow.
    pub hvt_map: bool,
    /// The game's language (`tr_tr`…), from its config.
    pub language: Option<String>,
    /// The profile has the game's time zones on (Options › Gameplay › Time zones: "Only time" or "Full
    /// info"): the game's clock shows the time of the country the truck is in.
    pub time_zones: bool,
    /// The profile's units (Options › Regional settings): miles and mph (`true`), or kilometres and km/h;
    /// `None` when its options don't say.
    pub mph: Option<bool>,
    /// The passenger job the save has (its stops, when each leg is due): the cab's timetable shows it, the
    /// SDK's `bus_job` having only the leg's index.
    pub bus: Option<BusSchedule>,
    /// The names of that job's stops in the game's language (`bus_stop.viewpoints.chzurichw` › 苏黎世西区).
    pub stops: Option<Arc<StopNames>>,
}

/// The speakers of the parts of the truck the SDK names (`None`: not found in the save, or no part with any).
#[derive(Clone, Debug, PartialEq)]
pub struct PartSpeakers {
    pub truck: TruckInfo,
    pub speakers: Option<Vec<Speaker>>,
}

pub struct PlayerWatch {
    pub updates: Receiver<Player>,
    /// The selected profile's declarations, available even before its first save.
    pub receivers: Receiver<(Kind, profiles::GpsReceivers)>,
    pub speakers: Receiver<PartSpeakers>,
    trucks: Sender<TruckInfo>,
}

impl PlayerWatch {
    /// The truck the player is in now (the SDK's), for its parts' speakers.
    pub fn truck(&self, truck: TruckInfo) {
        let _ = self.trucks.send(truck);
    }

    /// Watches the files of the game the plugin says it's in (`bridge`); before any game runs, ETS2's, and after
    /// one closes, the last one's.
    pub fn start(bridge: Arc<BridgeMapping>) -> Self {
        let (sender, updates) = mpsc::channel();
        let (receiver_sender, receivers) = mpsc::channel();
        let (speakers_sender, speakers) = mpsc::channel();
        let (trucks, truck_updates) = mpsc::channel::<TruckInfo>();
        let _ = std::thread::Builder::new().name("westplay-player".into()).spawn(move || {
            // The game's Documents folder, and for the mods a profile plays its Workshop folder and version (if
            // it's found): looked for again as the game played changes.
            let mut kind = Kind::Ets2;
            let mut documents = places::game_documents(kind);
            let mut game = game::find(kind).into_iter().next();
            let mut last: Option<(PathBuf, SystemTime, Option<SystemTime>)> = None;
            let mut declarations = ReceiverWatch::default();
            // The truck the player is in, the save's trucks and the profile's mods' files (in load order), and
            // what the parts' speakers were last found from.
            let mut truck: Option<TruckInfo> = None;
            let mut saved: Vec<SavedTruck> = Vec::new();
            let mut mod_files: Vec<PathBuf> = Vec::new();
            let mut found_from: Option<(TruckInfo, Option<SavedTruck>, Vec<PathBuf>)> = None;
            // The passenger job's stops' names, in the game's language: read again when the language or the
            // mods change (`stops_from`).
            let mut stops: Option<Arc<StopNames>> = None;
            let mut stops_from: Option<(String, usize, PathBuf)> = None;
            // Said once while there's no save to read: what was looked in, and what the game says is playing.
            let mut said_missing = false;
            loop {
                if let Some(played) = Kind::of_bridge(bridge.bridge().plugin.game.load(Ordering::Acquire))
                    && played != kind
                {
                    kind = played;
                    // The host invalidates the previous game's registry immediately.
                    // Only publish this game's table once we know what it contains.
                    declarations = ReceiverWatch::default();
                    documents = places::game_documents(kind);
                    game = game::find(kind).into_iter().next();
                    // Its saves, its trucks and its mods, from the start.
                    (last, saved, mod_files, found_from) = (None, Vec::new(), Vec::new(), None);
                    log!("player: {} ({:?})", kind.name(), documents.as_deref().map(Path::display));
                }
                // The newest save of the profile the game has selected (its log), else the newest of all: of the
                // Documents folder's profiles and the Steam account's signed in now (its Steam Cloud's).
                let userdata = places::steam_user();
                // Twice: the folders are worked out once at start, when Steam may still be writing the launch
                // options the game's `-homedir` is in — then they'd be missed for the whole run (2026-12-06: a
                // player's timetable had no legs until WestPlay was restarted). Looked for again here instead.
                let mut latest = None;
                let mut selected = documents.as_deref().and_then(profiles::selected);
                for _ in 0..2 {
                    latest = documents.as_deref().and_then(|dir| {
                        let of_selected = selected.as_deref().and_then(|name| {
                            save::latest_of(dir, userdata.as_deref(), kind.steam_app(), |folder| {
                                profiles::name_from_folder(folder).as_deref() == Some(name)
                            })
                        });
                        of_selected.or_else(|| save::latest(dir, userdata.as_deref(), kind.steam_app()))
                    });
                    if latest.is_some() {
                        break;
                    }
                    documents = places::game_documents(kind);
                    game = game::find(kind).into_iter().next();
                    selected = documents.as_deref().and_then(profiles::selected);
                }
                // A save from another profile is still useful for player data, never for screen control.
                let rules = match documents.as_deref() {
                    Some(dir) => declarations.scan(kind, dir, userdata.as_deref(), game.as_ref(), selected.as_deref()),
                    None => declarations.update(&[]),
                };
                if let Some(rules) = rules
                    && receiver_sender.send((kind, rules)).is_err()
                {
                    return;
                }
                let stamped = latest.and_then(|path| Some((std::fs::metadata(&path).ok()?.modified().ok()?, path)));
                if stamped.is_none() && !said_missing {
                    said_missing = true;
                    log!(
                        "save: none found (documents {:?}, profile {:?}, steam user {:?})",
                        documents.as_deref().map(Path::display),
                        selected,
                        places::steam_user().as_deref().map(Path::display)
                    );
                } else if stamped.is_some() {
                    said_missing = false;
                }
                // The profile's options (its time zones) are saved apart from its saves.
                let options = stamped.as_ref().and_then(|(_, path)| profile_config(path));
                let options_written = options.as_deref().and_then(|file| std::fs::metadata(file).ok()?.modified().ok());
                if let Some((modified, path)) = stamped
                    && last.as_ref() != Some(&(path.clone(), modified, options_written))
                {
                    match read_units(&path) {
                        Ok(units) => {
                            let mods = save::profile_of(&path)
                                .and_then(|profile| read_units(&profile).ok())
                                .map(|units| save::active_mods(&units))
                                .unwrap_or_default();
                            let mod_dir = documents.as_deref().map(|dir| dir.join("mod")).unwrap_or_default();
                            let found: Vec<_> =
                                mods.iter().map(|listed| find_mod(kind, listed, game.as_ref(), &mod_dir)).collect();
                            // HVT's maps by their name, or (any name) by what's in them and who made them.
                            let hvt_map =
                                mods.iter().zip(&found).any(|(listed, m)| is_hvt_map(listed) || m.is_hvt_map());
                            saved = fitted::saved_trucks(&units);
                            mod_files = found.into_iter().filter_map(|m| m.files).collect();
                            let config = options.as_deref().and_then(|file| std::fs::read_to_string(file).ok());
                            let language = documents.as_deref().and_then(game_language);
                            let bus = save::bus_schedule(&units);
                            // Only a job's stops need names; they're read from the game's own text.
                            if bus.is_some()
                                && let (Some(game), Some(language)) = (game.as_ref(), language.as_deref())
                            {
                                let key = (language.to_owned(), mod_files.len(), game.dir.clone());
                                if stops_from.as_ref() != Some(&key) {
                                    stops = stop_names(game, &mod_files, language).map(Arc::new);
                                    stops_from = Some(key);
                                }
                            }
                            let player = Player {
                                garages: save::garages(&units),
                                hvt_map,
                                language,
                                time_zones: config.as_deref().is_some_and(time_zones),
                                mph: config.as_deref().and_then(mph),
                                bus,
                                stops: stops.clone(),
                            };
                            if sender.send(player).is_err() {
                                return;
                            }
                        }
                        Err(error) => log!("save {}: {error}", path.display()),
                    }
                    last = Some((path, modified, options_written));
                }
                // The speakers of the truck's parts, found again when the truck, its parts or the mods change.
                if let (Some(truck), Some(game)) = (truck, game.as_ref())
                    && speakers::by_parts(truck.id.as_str())
                {
                    let saved_truck = fitted::find(&saved, &truck).cloned();
                    let from = (truck, saved_truck, mod_files.clone());
                    if found_from.as_ref() != Some(&from) {
                        let speakers = part_speakers(&truck, from.1.as_ref(), &game.dir, &mod_files);
                        found_from = Some(from);
                        if speakers_sender.send(PartSpeakers { truck, speakers }).is_err() {
                            return;
                        }
                    }
                }
                // Then the next truck, or a while.
                match truck_updates.recv_timeout(CHECK_EVERY) {
                    Ok(first) => truck = Some(truck_updates.try_iter().last().unwrap_or(first)),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Self { updates, receivers, speakers, trucks }
    }
}

type FileStamps = Vec<(PathBuf, u64, SystemTime)>;

#[derive(Default)]
struct ReceiverWatch {
    selection: Option<(Option<String>, FileStamps)>,
    files: Vec<PathBuf>,
    stamps: Option<FileStamps>,
    published: Option<profiles::GpsReceivers>,
}

impl ReceiverWatch {
    fn scan(
        &mut self,
        kind: Kind,
        documents: &Path,
        steam_user: Option<&Path>,
        game: Option<&game::Game>,
        selected: Option<&str>,
    ) -> Option<profiles::GpsReceivers> {
        // Finding every mod in every profile opens all the archives. Only
        // repeat that work when the selection or the active mod lists change.
        let paths = profiles::profile_files(kind, documents, steam_user);
        let key = Self::stamps(&paths).map(|files| (selected.map(str::to_owned), files));
        if key.is_none() || self.selection != key {
            let all = profiles::find(kind, documents, steam_user, game);
            self.files = profiles::selected_index(&all, selected)
                .into_iter()
                .flat_map(|i| all[i].mods.iter().filter_map(|m| m.files.clone()))
                .collect();
            self.selection = key;
        }
        let files = std::mem::take(&mut self.files);
        let changed = self.update(&files);
        self.files = files;
        changed
    }

    fn stamps(files: &[PathBuf]) -> Option<FileStamps> {
        // An archive may be replaced in place. A folder timestamp misses nested edits.
        files.iter().map(|path| {
            let meta = std::fs::metadata(path).ok()?;
            meta.is_file().then_some((path.clone(), meta.len(), meta.modified().ok()?))
        }).collect()
    }

    /// Report the first result (including an empty table), then changes only.
    fn update(&mut self, files: &[PathBuf]) -> Option<profiles::GpsReceivers> {
        let stamps = Self::stamps(files);
        if stamps.is_some() && self.stamps == stamps {
            return None;
        }
        self.stamps = stamps;
        let rules = profiles::gps_receivers(files);
        if self.published.as_ref() == Some(&rules) {
            return None;
        }
        self.published = Some(rules.clone());
        Some(rules)
    }
}

/// The speakers of `truck`'s parts as `saved` (the save's of it) has them, read from the game in `game_dir` and the
/// mods' `mod_files`; `None` (said in the log) if it isn't in the save or none of its parts has speakers.
fn part_speakers(
    truck: &TruckInfo,
    saved: Option<&SavedTruck>,
    game_dir: &Path,
    mod_files: &[PathBuf],
) -> Option<Vec<Speaker>> {
    let name = format!("{} ({})", truck.id.as_str(), truck.plate.as_str());
    let Some(saved) = saved else {
        log!("speakers: {name} isn't in the save yet");
        return None;
    };
    let started = Instant::now();
    let found =
        fitted::mount(game_dir, mod_files, &saved.model).and_then(|files| fitted::speakers(&files, saved, truck.head));
    let took = started.elapsed().as_secs_f32();
    match found {
        Ok(Some(fitted)) => {
            log!(
                "speakers: {name}, {} from its parts in {took:.1} s: {}",
                fitted.speakers.len(),
                fitted.parts.join(", ")
            );
            Some(fitted.speakers)
        }
        Ok(None) => {
            log!("speakers: {name}: none of its parts has speakers known ({took:.1} s)");
            None
        }
        Err(error) => {
            log!("speakers: {name}: its parts couldn't be read: {error}");
            None
        }
    }
}

fn read_units(path: &Path) -> Result<Vec<westplay_mapdata::sii::Unit>, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    save::read(&data).map_err(|e| e.to_string())
}

/// The names of the passenger job's stops in `language`, from the game in `game` and its `mod_files` (in load
/// order, so a mod's text replaces the game's).
fn stop_names(game: &game::Game, mod_files: &[PathBuf], language: &str) -> Option<StopNames> {
    use westplay_mapdata::archive::Archive;
    use westplay_mapdata::files::{GameFiles, Mount};

    let mut files = GameFiles::install(&game.dir).ok()?;
    for path in mod_files {
        if path.is_dir() {
            files.mount(Mount::Folder(path.clone()));
        } else if let Ok(archive) = Archive::open(path) {
            files.mount(Mount::Archive(archive));
        }
    }
    let started = Instant::now();
    match StopNames::load(&files, language) {
        Ok(names) => {
            log!("stops: {} names ({language}) in {:.1} s", names.len(), started.elapsed().as_secs_f32());
            Some(names)
        }
        Err(error) => {
            log!("stops: {language} names couldn't be read: {error}");
            None
        }
    }
}

/// The game's language, from its config (`uset g_lang_init "tr_tr"`).
fn game_language(game_documents: &Path) -> Option<String> {
    locale::game_language(&std::fs::read_to_string(game_documents.join("config.cfg")).ok()?)
}

/// The options file of a save's profile (`profiles/<profile>/config.cfg`).
fn profile_config(save: &Path) -> Option<PathBuf> {
    Some(save::profile_of(save)?.parent()?.join("config.cfg"))
}

/// Whether a profile's options (its `config.cfg`) are in miles: `uset g_mph "1"` (the game's UK and USA regional
/// profiles: def/regional_settings), `"0"` kilometres (Europe's); `None` when not written.
fn mph(config: &str) -> Option<bool> {
    config.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("uset") && words.next() == Some("g_mph"))
            .then(|| words.next().map(|value| value.trim_matches('"') == "1"))
            .flatten()
    })
}

/// Whether a profile's options (its `config.cfg`) have the game's time zones on: `uset g_time_zones "1"`
/// ("Only time") or `"2"` ("Full info"); `"0"`, or none written, is off.
fn time_zones(config: &str) -> bool {
    config.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("uset")
            && words.next() == Some("g_time_zones")
            && words.next().is_some_and(|value| !matches!(value.trim_matches('"'), "" | "0"))
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn receiver_selection_matches_setup_even_without_a_save() {
        use super::{Kind, profiles::{Profile, selected_index}};

        let profiles = ["recent", "new"].map(|name| Profile { name: name.into(), ..Profile::new_player(Kind::Ets2) });
        assert_eq!(selected_index(&profiles, Some("new")), Some(1));
        assert_eq!(selected_index(&profiles, None), None);
        assert_eq!(selected_index(&profiles[..1], None), Some(0));
        assert_eq!(selected_index(&profiles[..1], Some("missing")), None);
        assert_eq!(selected_index(&[], None), None);
    }

    #[test]
    fn missing_profile_publishes_an_empty_table_once_per_game() {
        let mut watch = super::ReceiverWatch::default();
        assert_eq!(watch.update(&[]), Some(Default::default()));
        assert_eq!(watch.update(&[]), None);
        watch = super::ReceiverWatch::default();
        assert_eq!(watch.update(&[]), Some(Default::default()));
    }

    #[test]
    fn reads_whether_the_profile_is_in_miles() {
        assert_eq!(super::mph("uset g_hud_speed_limit \"1\"
uset g_mph \"1\"
"), Some(true));
        assert_eq!(super::mph("uset g_mph \"0\"
"), Some(false));
        assert_eq!(super::mph("uset g_mpg \"2\"
uset g_lang_init \"tr_tr\"
"), None);
    }

    #[test]
    fn reads_whether_the_profile_has_time_zones_on() {
        assert!(!super::time_zones("uset g_hud_speed_limit \"1\"\nuset g_time_zones \"0\"\n"));
        assert!(super::time_zones("uset g_time_zones \"1\"\r\n"));
        assert!(super::time_zones("uset g_heavy_cargo_popup \"1\"\nuset g_time_zones \"2\"\n"));
        assert!(!super::time_zones("uset g_lang_init \"tr_tr\"\n"));
    }

    #[test]
    fn finds_the_options_of_a_saves_profile() {
        assert_eq!(
            super::profile_config(Path::new("profiles/57/save/autosave/game.sii")),
            Some(PathBuf::from("profiles/57/config.cfg"))
        );
    }
}
