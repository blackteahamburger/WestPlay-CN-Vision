//! The trucks WestPlay is made for, as players know them, and whether a game has each: a truck's screen is
//! drawn by the GPS script its interior names (`gps_path`), and WestPlay draws on the screens whose scripts
//! its mod patches (`westplay_shared::screen_layouts`).
//!
//! From the game's own definitions (1.61): most trucks' interiors name the stock `/ui/gps.sii` (`generic`,
//! the Scania S and R with their 7" screen among them); the DAF 2021 (XF, XG, XG+) names
//! `daf_2021_gps.sii`; the Scania S and R's Smart Dash interior (`interior/computers_2025.sui`)
//! `scania_2025_gps.sii`; the Renault T's 2024 interior `renault_t_2024_gps.sii`; the Iveco S-Way's
//! `iveco_sway_ic10_gps.sii` (its UK interiors' `iveco_sway_ic10_gps_mph.sii`).

use westplay_mapdata::files::GameFiles;

use crate::game::Kind;
use crate::profiles::Profile;

/// How a game has a truck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The game's own (or a DLC's): its definition, `def/vehicle/truck/<id>/data.sii`.
    Game(&'static str),
    /// A bus of the game's (the Coaches DLC's, 2026-11-12: buses its own kind of vehicle beside trucks): its
    /// definition, `def/vehicle/bus/<id>/data.sii`.
    Bus(&'static str),
    /// A mod's, found by these words (all of them, in its name or file name): installed (in the game's `mod`
    /// folder or the Workshop), active in a profile or not.
    Mod(&'static [&'static str]),
    /// Any truck: WestPlay's tablet, in every game.
    Any,
}

/// A truck WestPlay is made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Truck {
    pub id: &'static str,
    /// As players know it (in English).
    pub name: &'static str,
    pub source: Source,
    /// The screen layout WestPlay draws on in it (`westplay_shared::screen_layouts`), `None`: not yet.
    pub layout: Option<&'static str>,
}

/// ETS2's.
pub const TRUCKS: &[Truck] = &[
    Truck { id: "daf-xf-2021", name: "DAF XF 2021", source: Source::Game("daf.2021"), layout: Some("daf-2021") },
    Truck { id: "daf-xg-2021", name: "DAF XG & XG+ 2021", source: Source::Game("daf.2021"), layout: Some("daf-2021") },
    Truck {
        id: "daf-xf-electric",
        name: "DAF XF Electric",
        source: Source::Game("daf.xf_electric"),
        layout: Some("daf-2021"),
    },
    Truck { id: "daf-xd", name: "DAF XD", source: Source::Game("daf.xd"), layout: Some("daf-2021") },
    Truck {
        id: "jasper-daf-2021",
        name: "Jasper’s DAF 2021",
        source: Source::Mod(&["jasper", "daf"]),
        layout: Some("daf-2021"),
    },
    Truck {
        id: "scania-7",
        name: "Scania S and R - 7\" screen",
        source: Source::Game("scania.s_2016"),
        layout: Some("generic"),
    },
    Truck {
        id: "scania-s-bev",
        name: "Scania S BEV - 7\" screen",
        source: Source::Game("scania.s_2024e"),
        layout: Some("generic"),
    },
    Truck {
        id: "scania-smart-dash",
        name: "Scania S and R - Smart Dash",
        source: Source::Game("scania.s_2016"),
        layout: Some("scania-2025"),
    },
    Truck { id: "iveco-sway", name: "Iveco S-Way", source: Source::Game("iveco.sway"), layout: Some("iveco-sway") },
    Truck {
        id: "renault-t-2024",
        name: "Renault T (2024)",
        source: Source::Game("renault.t"),
        layout: Some("renault-t-2024"),
    },
    // The MAN TGX 2020's screen is the Iveco S-Way's script (`crates/shared/screens/stock.json`).
    Truck {
        id: "man-tgx-2020",
        name: "MAN TGX (2020)",
        source: Source::Game("man.tgx_2020"),
        layout: Some("iveco-sway"),
    },
    Truck {
        id: "volvo-fh-2021",
        name: "Volvo FH (2021)",
        source: Source::Game("volvo.fh_2021"),
        layout: Some("volvo-fh"),
    },
    Truck {
        id: "volvo-fh-2024",
        name: "Volvo FH (2024)",
        source: Source::Game("volvo.fh_2024"),
        layout: Some("volvo-fh"),
    },
    // Oyuncuyusbis' coaches (mods), WestPlay on their Gps part (owner 2026-11-16: "all four busses get them in their
    // GPS tablet part just like Setra"), the MAN Lion's Coach's the game's portable navigator in its dashboard set.
    Truck {
        id: "travego-16-shd",
        name: "Mercedes-Benz Travego 16 SHD (Oyuncuyusbis)",
        source: Source::Mod(&["travego"]),
        layout: Some("ob-gps"),
    },
    Truck {
        id: "man-lions-coach",
        name: "MAN Lion's Coach (Oyuncuyusbis)",
        source: Source::Mod(&["lions", "coach"]),
        layout: Some("ob-gps"),
    },
    Truck {
        id: "setra-s516-hd",
        name: "Setra S 516 HD/2 (Oyuncuyusbis)",
        source: Source::Mod(&["setra", "516"]),
        layout: Some("ob-gps"),
    },
    Truck {
        id: "setra-s531-dt",
        name: "Setra S 531 DT (Oyuncuyusbis)",
        source: Source::Mod(&["setra", "531"]),
        layout: Some("ob-gps"),
    },
    // The Coaches DLC's buses, WestPlay on their own screens.
    Truck {
        id: "scania-touring",
        name: "Scania Touring",
        source: Source::Bus("scania.touring_23"),
        layout: Some("scania-touring"),
    },
    Truck {
        id: "man-lions-coach-2024",
        name: "MAN Lion's Coach (2024)",
        source: Source::Bus("man.lions_24"),
        layout: Some("man-lions-24"),
    },
    Truck {
        id: "volvo-9700-dd",
        name: "Volvo 9700 DD",
        source: Source::Bus("volvo.9700_23"),
        layout: Some("volvo-9700-dd"),
    },
    // Any other truck, with WestPlay's tablet on its dashboard (owner 2026-10-24).
    Truck {
        id: "any-truck-tablet",
        name: "Any truck – with the WestPlay tablet",
        source: Source::Any,
        layout: Some("tablet"),
    },
];

/// ATS's: the trucks WestPlay draws on the screen of (the screens lingbz112's 2.4.0-2 work brought, 2026-11-17:
/// the Cascadia's digital dash, the Western Star 57X, the Volvo VNL's 7" and 9" screens), and the tablet in any.
/// The rest of its trucks have no screen of WestPlay's yet.
pub const ATS_TRUCKS: &[Truck] = &[
    Truck {
        id: "volvo-vnl-2018",
        name: "Volvo VNL (2018)",
        source: Source::Game("volvo.vnl2018"),
        layout: Some("vnl"),
    },
    Truck {
        id: "volvo-vnl-2025",
        name: "Volvo VNL (2025)",
        source: Source::Game("volvo.vnl2025"),
        layout: Some("vnl-new"),
    },
    Truck { id: "volvo-vnr-electric", name: "Volvo VNR Electric", source: Source::Game("volvo.vnr_e"), layout: None },
    Truck {
        id: "freightliner-cascadia-2019",
        name: "Freightliner Cascadia (2019) - digital dash",
        source: Source::Game("freightliner.cascadia2019"),
        layout: Some("cascadia"),
    },
    Truck {
        id: "freightliner-cascadia-2024",
        name: "Freightliner Cascadia (2024) - digital dash",
        source: Source::Game("freightliner.cascadia2024"),
        layout: Some("cascadia"),
    },
    Truck {
        id: "kenworth-t680-2022",
        name: "Kenworth T680 (2022)",
        source: Source::Game("kenworth.t680_2022"),
        layout: None,
    },
    Truck {
        id: "western-star-57x",
        name: "Western Star 57X",
        source: Source::Game("westernstar.57x"),
        layout: Some("westernstar-57x"),
    },
    Truck { id: "western-star-49x", name: "Western Star 49X", source: Source::Game("westernstar.49x"), layout: None },
    Truck { id: "mack-anthem", name: "Mack Anthem", source: Source::Game("mack.anthem"), layout: None },
    Truck { id: "mack-pinnacle", name: "Mack Pinnacle", source: Source::Game("mack.pinnacle"), layout: None },
    Truck { id: "peterbilt-579", name: "Peterbilt 579", source: Source::Game("peterbilt.579"), layout: None },
    Truck {
        id: "any-truck-tablet",
        name: "Any truck – with the WestPlay tablet",
        source: Source::Any,
        layout: Some("tablet"),
    },
];

/// The trucks WestPlay is made for in the game `kind`.
pub fn trucks(kind: Kind) -> &'static [Truck] {
    match kind {
        Kind::Ets2 => TRUCKS,
        Kind::Ats => ATS_TRUCKS,
    }
}

/// Whether a player can have WestPlay in a truck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// It's in their game, and WestPlay draws on its screen.
    Ready,
    /// It isn't in their game (a DLC they don't have, a mod they don't play with).
    NotInGame,
    /// It's in their game, but WestPlay doesn't draw on its screen yet.
    NotYet,
}

/// Each truck WestPlay is made for in the game `kind`, in `files` (the game), with the layouts its mod patched
/// there (`patched`); a mod's truck by the player's profiles' mods and the mods installed (`installed`:
/// `profiles::installed`), active or not.
pub fn fit(
    kind: Kind,
    files: &GameFiles,
    patched: &[&str],
    profiles: &[Profile],
    installed: &[String],
) -> Vec<(Truck, Fit)> {
    trucks(kind)
        .iter()
        .map(|truck| {
            let in_game = match truck.source {
                Source::Game(id) => files.read(&format!("def/vehicle/truck/{id}/data.sii")).ok().flatten().is_some(),
                Source::Bus(id) => files.read(&format!("def/vehicle/bus/{id}/data.sii")).ok().flatten().is_some(),
                Source::Mod(words) => {
                    let has = |named: &str| {
                        let named = named.to_lowercase();
                        words.iter().all(|word| named.contains(word))
                    };
                    profiles.iter().flat_map(|profile| &profile.mods).any(|m| has(&format!("{} {}", m.package, m.name)))
                        || installed.iter().any(|named| has(named))
                }
                Source::Any => true,
            };
            let fit = match truck.layout {
                _ if !in_game => Fit::NotInGame,
                Some(layout) if patched.contains(&layout) => Fit::Ready,
                // Its screen's script isn't in this game (or WestPlay doesn't draw on it yet).
                _ => Fit::NotYet,
            };
            (*truck, fit)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{MapContent, Mod};
    use westplay_mapdata::files::Mount;

    fn game_with(trucks: &[&str]) -> (GameFiles, std::path::PathBuf) {
        // ETS2 and ATS fixtures may contain the same number of vehicles and run in parallel.
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("westplay-trucks-{}-{serial}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for id in trucks {
            let dir = root.join("def/vehicle/truck").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("data.sii"), "SiiNunit\n{\n}\n").unwrap();
        }
        (GameFiles::new(vec![Mount::Folder(root.clone())]), root)
    }

    fn profile_with(mods: &[(&str, &str)]) -> Profile {
        let mut profile = Profile::new_player(crate::game::Kind::Ets2);
        profile.mods = mods
            .iter()
            .map(|(package, name)| Mod {
                package: (*package).into(),
                name: (*name).into(),
                files: None,
                categories: vec![],
                author: None,
                map: MapContent::default(),
                problem: None,
            })
            .collect();
        profile
    }

    #[test]
    fn displayed_vehicles_have_unique_ids_and_known_layouts() {
        for kind in [Kind::Ets2, Kind::Ats] {
            let mut ids = std::collections::BTreeSet::new();
            for truck in trucks(kind) {
                assert!(ids.insert(truck.id), "duplicate catalog entry {}", truck.id);
                if let Some(layout) = truck.layout {
                    assert!(westplay_shared::screen_layouts().iter().any(|s| s.id == layout), "{layout}");
                }
            }
        }
    }

    #[test]
    fn a_bus_is_found_among_the_games_buses() {
        let root = std::env::temp_dir().join(format!("westplay-trucks-buses-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for model in ["scania.touring_23", "volvo.9700_23"] {
            let dir = root.join("def/vehicle/bus").join(model);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("data.sii"), "SiiNunit\r\n{\r\n}\r\n").unwrap();
        }
        let files = GameFiles::new(vec![Mount::Folder(root.clone())]);
        let fits = fit(Kind::Ets2, &files, &["scania-touring", "man-lions-24", "volvo-9700-dd"], &[], &[]);
        let _ = std::fs::remove_dir_all(&root);
        let of = |id: &str| fits.iter().find(|(truck, _)| truck.id == id).unwrap().1;
        // The Scania and Volvo are in the bus definitions; the MAN is absent from the fixture.
        assert_eq!(of("scania-touring"), Fit::Ready);
        assert_eq!(of("volvo-9700-dd"), Fit::Ready);
        assert_eq!(of("man-lions-coach-2024"), Fit::NotInGame);
    }

    #[test]
    fn tells_which_trucks_a_player_can_have_westplay_in() {
        let (files, root) = game_with(&["daf.2021", "scania.s_2016", "iveco.sway"]);
        let profiles = [profile_with(&[("Jaspers_DAF_2021_v1.2", "DAF 2021 Jasper")])];
        let fits = fit(Kind::Ets2, &files, &["generic", "daf-2021"], &profiles, &[]);
        let of = |name: &str| fits.iter().find(|(truck, _)| truck.name.starts_with(name)).unwrap().1;
        assert_eq!(of("DAF XF"), Fit::Ready);
        assert_eq!(of("Jasper"), Fit::Ready);
        assert_eq!(of("Scania S and R - 7"), Fit::Ready);
        // Its script isn't in this game.
        assert_eq!(of("Scania S and R - Smart Dash"), Fit::NotYet);
        // Its scripts weren't patched (the DLC's not in this game's files).
        assert_eq!(of("Iveco"), Fit::NotYet);
        let with_sway = fit(Kind::Ets2, &files, &["iveco-sway"], &profiles, &[]);
        assert_eq!(with_sway.iter().find(|(truck, _)| truck.name.starts_with("Iveco")).unwrap().1, Fit::Ready);
        // Not in the game.
        assert_eq!(of("Renault"), Fit::NotInGame);
        // Any truck with the tablet: in every game, once the mod has it.
        assert_eq!(of("Any truck"), Fit::NotYet);
        let with_tablet = fit(Kind::Ets2, &files, &["tablet"], &profiles, &[]);
        assert_eq!(with_tablet.iter().find(|(truck, _)| truck.name.starts_with("Any truck")).unwrap().1, Fit::Ready);
        let jasper = |installed: &[String]| {
            fit(Kind::Ets2, &files, &["daf-2021"], &[], installed)
                .iter()
                .find(|(t, _)| t.name.starts_with("Jasper"))
                .unwrap()
                .1
        };
        // Neither installed nor in a profile.
        assert_eq!(jasper(&[]), Fit::NotInGame);
        // Installed in the mod folder (its file's name), active in no profile: it's in the game all the same.
        assert_eq!(jasper(&["Jaspers_DAF_2021_v1.2".into()]), Fit::Ready);
        // A Workshop item, by its manifest's name.
        assert_eq!(jasper(&["DAF 2021 by Jasper".into()]), Fit::Ready);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn atss_trucks_are_its_own_on_its_own_screens() {
        let (files, root) = game_with(&["volvo.vnl2018", "freightliner.cascadia2019", "mack.anthem"]);
        // The screens WestPlay's ATS mod patches (`westplay_shared::screen_layouts`): its own, Cascadia's, 57X's.
        let patched = ["generic", "tablet", "vnl", "vnl-new", "cascadia", "westernstar-57x"];
        let fits = fit(Kind::Ats, &files, &patched, &[], &[]);
        let of = |id: &str| fits.iter().find(|(truck, _)| truck.id == id).unwrap().1;
        assert_eq!(of("volvo-vnl-2018"), Fit::Ready);
        assert_eq!(of("freightliner-cascadia-2019"), Fit::Ready);
        // In the game, but WestPlay draws on no screen of its yet.
        assert_eq!(of("mack-anthem"), Fit::NotYet);
        assert_eq!(of("peterbilt-579"), Fit::NotInGame);
        assert_eq!(of("any-truck-tablet"), Fit::Ready);
        // A screen's script the game doesn't have: not ready there.
        let without = fit(Kind::Ats, &files, &["generic", "tablet"], &[], &[]);
        assert_eq!(without.iter().find(|(t, _)| t.id == "volvo-vnl-2018").unwrap().1, Fit::NotYet);
        // None of ETS2's.
        assert!(fits.iter().all(|(truck, _)| !truck.id.starts_with("daf-")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_man_tgx_2020_is_on_the_iveco_sways_screen() {
        let (files, root) = game_with(&["man.tgx_2020", "iveco.sway"]);
        let fits = fit(Kind::Ets2, &files, &["iveco-sway"], &[], &[]);
        let of = |id: &str| fits.iter().find(|(truck, _)| truck.id == id).unwrap().1;
        assert_eq!(of("man-tgx-2020"), Fit::Ready);
        assert_eq!(of("iveco-sway"), Fit::Ready);
        let _ = std::fs::remove_dir_all(&root);
    }
}
