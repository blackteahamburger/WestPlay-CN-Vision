//! Read-only setup data embedded in the installer. Layout IDs refer to the shared
//! registry, which supplies script paths, material names and texture dimensions.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::LazyLock;

use serde::Deserialize;

use super::{ShownPart, screen_layouts};

pub(super) const SOURCE: &str = include_str!("rules.json");

static RULES: LazyLock<Rules<'static>> = LazyLock::new(|| {
    let rules: Rules<'static> = serde_json::from_str(SOURCE).expect("invalid built-in GPS rules");
    rules.validate();
    rules
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rules<'a> {
    #[serde(borrow)]
    crops: Vec<Placement<'a>>,
    #[serde(borrow)]
    windows: Vec<Placement<'a>>,
    #[serde(borrow)]
    copies: Vec<ScreenCopy<'a>>,
    #[serde(borrow)]
    interiors: Vec<InteriorGroup<'a>>,
    #[serde(borrow)]
    screens: Vec<ScreenSize<'a>>,
    #[serde(borrow)]
    patched_screens: Vec<ScreenSize<'a>>,
}

/// Fractions of the screen-on group, or of the window for scripts without that group.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Placement<'a> {
    layout: &'a str,
    part: ShownPart,
}

/// Interiors with the same script but different displays get a copy of the script,
/// the screens file and any associated dashboard text looks.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ScreenCopy<'a> {
    pub layout: &'a str,
    pub source_layout: &'a str,
    pub screens: &'a str,
    pub own_screens: &'a str,
    pub interiors: Vec<&'a str>,
    pub marker: &'a str,
}

/// Interiors with an implicit GPS resolution. A group is updated as a whole.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InteriorGroup<'a> {
    pub layout: &'a str,
    pub directories: Vec<&'a str>,
    pub skip: &'a str,
    pub size: (u32, u32),
    // Quoted display sizes in diagnostics require JSON unescaping.
    #[serde(borrow)]
    pub missing: Cow<'a, str>,
}

/// A screens file with an explicit GPS size. The patched-only list is also
/// checked on DLC changes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ScreenSize<'a> {
    pub layout: &'a str,
    pub path: &'a str,
    pub size: (u32, u32),
}

pub(super) fn shown(layout: &str) -> Option<&'static ShownPart> {
    RULES.crops.iter().find(|p| p.layout == layout).map(|p| &p.part)
}

pub(super) fn window(layout: &str) -> Option<&'static ShownPart> {
    RULES.windows.iter().find(|p| p.layout == layout).map(|p| &p.part)
}

pub(super) fn copy(layout: &str) -> Option<&'static ScreenCopy<'static>> {
    RULES.copies.iter().find(|copy| copy.layout == layout)
}

pub(super) fn interiors() -> &'static [InteriorGroup<'static>] {
    &RULES.interiors
}

pub(super) fn screens() -> &'static [ScreenSize<'static>] {
    &RULES.screens
}

pub(super) fn patched_screens() -> &'static [ScreenSize<'static>] {
    &RULES.patched_screens
}

/// A copy or resolution override must name its exact source unambiguously.
pub(super) fn single_script(id: &str) -> Result<&'static str, String> {
    match screen_layouts().iter().find(|layout| layout.id == id).map(|layout| layout.gps_scripts) {
        Some([script]) => Ok(*script),
        _ => Err(format!("expected one GPS script for layout {id}")),
    }
}

impl Rules<'_> {
    fn validate(&self) {
        let mut layouts = BTreeSet::new();
        for placement in self.crops.iter().chain(&self.windows) {
            let (id, part) = (placement.layout, placement.part);
            assert!(layouts.insert(id), "duplicate placement for {id}");
            assert!(screen_layouts().iter().any(|l| l.id == id && !l.gps_scripts.is_empty()), "{id}");
            assert!(0.0 <= part.left && part.left < part.right && part.right <= 1.0, "{id}");
            assert!(0.0 <= part.top && part.top < part.bottom && part.bottom <= 1.0, "{id}");
        }
        let mut paths = BTreeSet::new();
        for copy in &self.copies {
            assert!(layouts.insert(copy.layout), "duplicate placement for {}", copy.layout);
            assert_ne!(single_script(copy.layout).unwrap(), single_script(copy.source_layout).unwrap());
            for dir in &copy.interiors {
                let path = format!("{dir}/{}", copy.own_screens);
                assert!(paths.insert(path.clone()), "duplicate screens output {path}");
            }
            assert!(!copy.interiors.is_empty() && !copy.marker.is_empty(), "{}", copy.layout);
        }
        for group in &self.interiors {
            single_script(group.layout).unwrap();
            assert!(!group.directories.is_empty() && !group.skip.is_empty(), "{}", group.layout);
            assert!(group.size.0 > 0 && group.size.1 > 0, "{}", group.layout);
        }
        for rule in self.screens.iter().chain(&self.patched_screens) {
            assert!(paths.insert(rule.path.to_owned()), "duplicate size override for {}", rule.path);
            single_script(rule.layout).unwrap();
            assert!(rule.size.0 > 0 && rule.size.1 > 0, "{}", rule.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_rules_reference_existing_gps_layouts() {
        LazyLock::force(&RULES);
        // Keep the exact original edge beside the badge and front blind-spot mirror.
        assert_eq!(shown("man-tgx-2020").unwrap().right, 956.0 / 1440.0);
    }
}
