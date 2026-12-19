//! Layouts shipped with WestPlay. Runtime mod declarations use the separate
//! receiver namespace and never need a new entry here.
use super::{SCREEN_HEIGHT, SCREEN_WIDTH, receiver::Receiver as AdaptiveReceiver};

pub const CLUSTER: &str = "cluster";
pub const TABLET: &str = "tablet";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenLayout {
    pub id: &'static str,
    /// Permanent offset in the DDS height and bridge code, independent of file order.
    pub slot: u16,
    pub gps_scripts: &'static [&'static str],
    pub page_height: u32,
    pub bus: bool,
    models: &'static [&'static str],
    glasses: &'static [(&'static str, Glass)],
}

include!(concat!(env!("OUT_DIR"), "/screens.rs"));

pub const CLUSTER_PAGE_HEIGHT: u32 = LAYOUTS[CLUSTER_INDEX].page_height;
pub const MAX_FIXED_TEXTURE_HEIGHT: u32 = SCREEN_HEIGHT + LAYOUTS[LAYOUTS.len() - 1].slot as u32;
// Fixed slots must fit a D3D11 texture, well below the receiver namespace.
const _: () = assert!(MAX_FIXED_TEXTURE_HEIGHT <= 1 << 14);

pub fn screen_layouts() -> &'static [ScreenLayout] {
    LAYOUTS
}

impl ScreenLayout {
    pub fn texture_height(index: usize) -> u32 {
        SCREEN_HEIGHT + u32::from(LAYOUTS[index].slot)
    }
}

fn fixed_index(layouts: &[ScreenLayout], slot: u32) -> Option<usize> {
    layouts.binary_search_by_key(&slot, |s| u32::from(s.slot)).ok()
}

/// Convert a local index to the stable code published to the other process.
/// Zero means no screen. Adaptive codes retain their original encoding.
pub fn screen_code(index: usize) -> u32 {
    if let Some(layout) = LAYOUTS.get(index) {
        return u32::from(layout.slot) + 1;
    }
    AdaptiveReceiver::from_index(index).map_or(0, |_| index as u32 + 1)
}

pub fn screen_index(code: u32) -> Option<usize> {
    let slot = code.checked_sub(1)?;
    if AdaptiveReceiver::from_index(slot as usize).is_some() {
        return Some(slot as usize);
    }
    fixed_index(LAYOUTS, slot)
}

pub fn screen_layout_for_texture(width: u32, height: u32) -> Option<usize> {
    if width != SCREEN_WIDTH {
        return AdaptiveReceiver::identify(width, height);
    }
    fixed_index(LAYOUTS, height.checked_sub(SCREEN_HEIGHT)?)
}

pub fn layout_id(index: usize) -> Option<&'static str> {
    AdaptiveReceiver::from_index(index).map(|_| "adaptive").or_else(|| LAYOUTS.get(index).map(|s| s.id))
}

pub fn page_height(index: usize) -> u32 {
    if let Some(r) = AdaptiveReceiver::from_index(index) {
        return r.place().height;
    }
    LAYOUTS.get(index).map_or(SCREEN_HEIGHT, |s| s.page_height)
}

/// The page is laid out at width × height, then projected onto columns × rows of the frame.
/// Project the whole composition together so browser tabs, videos and cursor share one coordinate system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PagePlace {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub columns: u32,
    pub rows: u32,
    pub height: u32,
}

/// Use the registered surface, the visible glass, or the full bundled frame.
pub fn page_place(index: usize, truck_id: &str) -> PagePlace {
    if let Some(r) = AdaptiveReceiver::from_index(index) {
        return r.place();
    }
    match glass(index, truck_id) {
        Some(glass) => glass.place(),
        None => PagePlace {
            left: 0,
            top: 0,
            width: SCREEN_WIDTH,
            columns: SCREEN_WIDTH,
            rows: SCREEN_HEIGHT,
            height: page_height(index),
        },
    }
}

/// A screen's glass on a part whose script WestPlay's image covers whole: the part of the image it shows (fractions
/// of it, from its left and its top) and its size (centimetres, from its model's screen piece: its corners and their
/// texture coordinates, `examples/cab_model` CAB_VERTS; the texture's rows counted from its bottom).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    pub width_cm: f64,
    pub height_cm: f64,
}

impl Glass {
    /// Round edges outwards to cover the last pixel of the underlying map.
    pub fn place(&self) -> PagePlace {
        let (width, rows) = (f64::from(SCREEN_WIDTH), f64::from(SCREEN_HEIGHT));
        let (left, right) = ((self.left * width).floor(), (self.right * width).ceil());
        let (top, bottom) = ((self.top * rows).floor(), (self.bottom * rows).ceil());
        let width = right - left;
        let height = (width * self.height_cm / self.width_cm).round();
        PagePlace {
            left: left as u32,
            top: top as u32,
            width: width as u32,
            columns: width as u32,
            rows: (bottom - top) as u32,
            height: height as u32,
        }
    }
}

fn model_id(id: &str) -> &str {
    id.strip_prefix("vehicle.").unwrap_or(id)
}

pub fn glass(index: usize, truck_id: &str) -> Option<Glass> {
    let model = model_id(truck_id);
    LAYOUTS.get(index)?.glasses.iter().find(|(id, _)| *id == model).map(|(_, glass)| *glass)
}

/// A shared GPS script can also be drawn on vehicles which must keep their own map.
pub fn screen_supported(index: usize, truck_id: &str) -> bool {
    LAYOUTS.get(index).is_some_and(|s| s.models.is_empty() || s.models.contains(&model_id(truck_id)))
}

pub fn layout_trucks(id: &str) -> &'static [&'static str] {
    LAYOUTS.iter().find(|s| s.id == id).map_or(&[], |s| s.models)
}

pub fn bus_layout(index: usize) -> bool {
    LAYOUTS.get(index).is_some_and(|s| s.bus)
}

pub fn cluster_layout(index: usize) -> bool {
    index == CLUSTER_INDEX
}

pub fn cluster_layout_index() -> usize {
    CLUSTER_INDEX
}

pub fn tablet_layout() -> usize {
    TABLET_INDEX
}

pub fn portable_layout(index: usize) -> bool {
    if let Some(r) = AdaptiveReceiver::from_index(index) {
        return r.mirror;
    }
    index == TABLET_INDEX || layout_id(index) == Some("gps-compat")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_dds_and_bridge_codes_still_select_the_same_scripts() {
        let original = include_str!("../screen_layouts.txt")
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'));
        for (slot, row) in original.enumerate() {
            let mut fields = row.split_whitespace();
            let id = fields.next().unwrap();
            let height = SCREEN_HEIGHT + slot as u32;
            let index = screen_layout_for_texture(SCREEN_WIDTH, height).expect(id);
            assert_eq!(layout_id(index), Some(id));
            assert_eq!(LAYOUTS[index].gps_scripts, fields.collect::<Vec<_>>());
            assert_eq!(ScreenLayout::texture_height(index), height);
            assert_eq!(screen_code(index), slot as u32 + 1);
            assert_eq!(screen_index(slot as u32 + 1), Some(index));
        }
        assert_eq!(screen_index(0), None);
        assert_eq!(screen_index(u32::MAX), None);
        assert_eq!(screen_code(usize::MAX), 0);
    }

    #[test]
    fn bundled_pages_fit_the_device() {
        for layout in LAYOUTS {
            assert!((1..=1 << 14).contains(&layout.page_height), "{}", layout.id);
            for (id, glass) in layout.glasses {
                let page = glass.place();
                assert!((1..=1 << 14).contains(&page.height), "{id}");
                assert!(page.width > 0 && page.left + page.columns <= SCREEN_WIDTH, "{id}");
                assert!(page.rows > 0 && page.top + page.rows <= SCREEN_HEIGHT, "{id}");
            }
        }
    }

    #[test]
    fn missing_slots_are_neither_reassigned_nor_claimed() {
        let sparse = [LAYOUTS[0], ScreenLayout { slot: 9, ..LAYOUTS[1] }];
        assert_eq!(fixed_index(&sparse, 1), None);
        assert_eq!(fixed_index(&sparse, 9), Some(1));
        assert_eq!(fixed_index(&sparse, 65536), None);
    }
}
