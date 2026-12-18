//! A receiver's glass, described by its own material, independent of truck identity.
//! Only the top-left 1280 x 720 texels carry pixels. Odd widths above 1280 and
//! padded heights distinguish these single-mip textures from the fixed layouts.
//! Keep in sync with tools/scripts/receiver_texture.py.
use super::{PagePlace, SCREEN_HEIGHT, SCREEN_WIDTH};

// The lower 16 bits are reserved for fixed texture indices. A receiver uses
// one frame-width of codes for each orientation and each of the two roles.
// Split the code into 64 padding rows per odd column (see receiver_texture.py).
const BASE: usize = 1 << 16;
const LONG: u32 = SCREEN_WIDTH;
const ORIENTATIONS: u32 = 2;
const MIRROR: u32 = ORIENTATIONS * LONG;
const CODES: u32 = 2 * MIRROR;
const ROWS: u32 = u64::BITS;
pub const MAX_HEIGHT: u32 = SCREEN_HEIGHT + ROWS;
const WORDS: usize = CODES.div_ceil(u64::BITS) as usize;

/// A texture's size is only an address. The host authorises addresses from
/// the active profile and the game's bundled accessories for one vehicle.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Registry {
    vehicle: super::FixedStr<64>,
    managed: u32,
    allowed: [u64; WORDS],
    tablets: [u64; WORDS],
}

// SAFETY: a NUL-padded byte array and integers only.
unsafe impl super::Plain for Registry {}

impl Registry {
    pub fn new(vehicle: super::FixedStr<64>, managed: bool) -> Self {
        Self { vehicle, managed: u32::from(managed), allowed: [0; WORDS], tablets: [0; WORDS] }
    }

    pub fn applies_to(&self, vehicle: &str) -> bool {
        !vehicle.is_empty() && self.vehicle.as_str() == vehicle
    }

    pub fn managed(&self) -> bool {
        self.managed != 0
    }

    pub fn register(&mut self, [width, height]: [u32; 2]) {
        if let Some(index) = Receiver::identify(width, height) {
            let code = index - BASE;
            self.allowed[code / u64::BITS as usize] |= 1 << (code % u64::BITS as usize);
        }
    }

    pub fn contains(&self, receiver: Receiver) -> bool {
        let code = receiver.code();
        self.allowed[(code / u64::BITS) as usize] & (1 << (code % u64::BITS)) != 0
    }

    /// The original tablet group includes GPS phones that used the tablet material.
    pub fn register_tablet(&mut self, address: [u32; 2]) {
        if let Some(index) = Receiver::identify(address[0], address[1]) {
            self.register(address);
            let code = index - BASE;
            self.tablets[code / u64::BITS as usize] |= 1 << (code % u64::BITS as usize);
        }
    }

    pub fn is_tablet(&self, receiver: Receiver) -> bool {
        let code = receiver.code();
        self.tablets[(code / u64::BITS) as usize] & (1 << (code % u64::BITS)) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receiver {
    short: u32,
    portrait: bool,
    pub mirror: bool,
}

impl Receiver {
    pub fn new(width: u32, height: u32, mirror: bool) -> Option<Self> {
        let long = width.max(height) as u64;
        let short = width.min(height) as u64;
        if short == 0 {
            return None;
        }
        let short = ((short * LONG as u64 + long / 2) / long) as u32;
        Some(Self { short: short.max(1), portrait: width < height, mirror })
    }

    fn code(self) -> u32 {
        self.short - 1 + LONG * self.portrait as u32 + MIRROR * self.mirror as u32
    }

    pub fn texture(self) -> (u32, u32) {
        let code = self.code();
        (SCREEN_WIDTH + 1 + 2 * (code / ROWS), SCREEN_HEIGHT + 1 + code % ROWS)
    }

    pub fn identify(width: u32, height: u32) -> Option<usize> {
        let x = width.checked_sub(SCREEN_WIDTH + 1)?;
        let y = height.checked_sub(SCREEN_HEIGHT + 1)?;
        if x / 2 >= CODES.div_ceil(ROWS) || x % 2 != 0 || y >= ROWS {
            return None;
        }
        let index = BASE + (x / 2 * ROWS + y) as usize;
        Self::from_index(index).map(|_| index)
    }

    pub fn from_index(index: usize) -> Option<Self> {
        let code = u32::try_from(index.checked_sub(BASE)?).ok()?;
        let short = code % LONG + 1;
        (code < CODES).then_some(Self { short, portrait: code / LONG % ORIENTATIONS != 0, mirror: code >= MIRROR })
    }

    pub fn place(self) -> PagePlace {
        // Fit the original canvas inside the page on either axis. If even
        // the long edge would exceed D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION,
        // scale *both* axes down rather than substituting a different ratio.
        const MAX_DIMENSION: u32 = 1 << 14;
        let short = self.short.max(SCREEN_HEIGHT).min(MAX_DIMENSION * self.short / LONG);
        let long = (LONG * short + self.short / 2) / self.short;
        let (width, height) = if self.portrait { (short, long) } else { (long, short) };
        PagePlace { left: 0, top: 0, width, columns: SCREEN_WIDTH, rows: SCREEN_HEIGHT, height }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_textures_round_trip_and_never_overlap_fixed_layouts() {
        for mirror in [false, true] {
            for portrait in [false, true] {
                for short in 1..=LONG {
                    let r = Receiver { mirror, portrait, short };
                    let (width, height) = r.texture();
                    let i = super::super::screen_layout_for_texture(width, height).unwrap();
                    assert_eq!(Receiver::from_index(i), Some(r));
                    assert_eq!(crate::screen_code(i), i as u32 + 1);
                    assert_eq!(crate::screen_index(crate::screen_code(i)), Some(i));
                    assert_eq!(super::super::portable_layout(i), mirror);
                    assert!(!super::super::screen_supported(i, "vehicle.example"));
                    let mut registry = Registry::new(super::super::FixedStr::new("vehicle.example"), true);
                    assert!(!registry.contains(r));
                    registry.register([width, height]);
                    assert!(registry.contains(r));
                    assert!(!registry.contains(Receiver { mirror: !mirror, ..r }));
                    assert!(registry.applies_to("vehicle.example"));
                    assert!(!registry.applies_to("vehicle.other"));
                    assert_eq!(super::super::page_place(i, ""), r.place());
                    assert_eq!(super::super::page_height(i), r.place().height);
                    assert!(width > SCREEN_WIDTH && height <= MAX_HEIGHT);
                    assert_eq!(Receiver::identify(width + 1, height), None);
                }
            }
        }
        assert!(Receiver::new(0, 10, false).is_none());
        assert!(Receiver::identify(u32::MAX, u32::MAX).is_none());
    }

    #[test]
    fn square_and_wide_or_tall_glass_have_no_bars() {
        for (w, h) in [(1, 1), (2, 3), (9, 16), (4, 3), (21, 9), (32, 9), (1, 16), (16, 1), (32, 1), (1, 40), (1, 1280)]
        {
            let p = Receiver::new(w, h, true).unwrap().place();
            assert_eq!((p.left, p.top, p.columns, p.rows), (0, 0, SCREEN_WIDTH, SCREEN_HEIGHT));
            assert!((p.width as f64 * h as f64 / (p.height as f64 * w as f64) - 1.).abs() < 0.002);
        }
    }
}
