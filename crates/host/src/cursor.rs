//! The screen's cursor, drawn by the host into each frame it shares with the game, where the mouse is at once.
//!
//! The page drew its own (`ui/src/cabin/shell/Cursor.tsx`), and each move went the whole way round before it
//! showed: the host passing it to the page, the page drawing its next frame, Windows composing and capturing
//! it, the game drawing it on its next frame (owner 2026-10-27: a cursor three or four frames behind the hand,
//! more at a game's 30 fps). Drawn here, the move shows in the next frame the game takes. The page still has
//! every move and click (hovering, pressing), and says whether what's under the cursor is light ([`set_light`]):
//! the cursor goes dark there, as it did.
//!
//! It looks as the page's did (`shell.css`, `.cursor`): a soft white dot with a ring, its shadow outside it,
//! shrinking while pressed; dark over something light; hidden as soon as interaction ends. Each change moves on
//! the page's own curve and times. The page is squeezed into the frame where it's laid out taller
//! (`webview::Stage::set_page_place`), and so is the dot: the game stretches the frame back, and it's round.
//!
//! [`set_light`]: Cursor::set_light

use std::time::{Duration, Instant};

use westplay_shared::{PagePlace, SCREEN_HEIGHT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_COMBINE_MODE_EXCLUDE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_MULTI_THREADED, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1, ID2D1DeviceContext,
    ID2D1Factory1, ID2D1Geometry, ID2D1GeometrySink, ID2D1GradientStopCollection, ID2D1PathGeometry,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{Interface, Result};
use windows_numerics::{Matrix3x2, Vector2};

use crate::gpu::Gpu;

/// The dot's radius, its ring's width inside its edge, its shadow's offset down and blur (CSS's blur radius:
/// a Gaussian of half of it), page pixels (`shell.css`, `.cursor-dot`).
const RADIUS: f32 = 22.0;
const RING: f32 = 2.0;
const SHADOW_DOWN: f32 = 4.0;
const SHADOW_BLUR: f32 = 16.0;
/// Furthest extent of the blur in page pixels at scale 1, including its downward offset.
const REACH: f32 = RADIUS + SHADOW_DOWN + 3.0 * SHADOW_BLUR / 2.0;
/// How small it is while pressed.
const PRESSED_SCALE: f32 = 0.82;
/// Duration of press and colour changes.
const SHRINK: Duration = Duration::from_millis(120);
const COLOUR: Duration = Duration::from_millis(260);

/// Scale each screen's dot by the short edge of its logical page, before projection into the frame.
/// Limit exceptionally small pages to keep a visible press animation.
pub fn page_scale(width: u32, height: u32) -> f32 {
    (width.min(height) as f32 / SCREEN_HEIGHT as f32).clamp(0.75, 1.5)
}

/// Apple's own curve, as every WestPlay transition moves on (`shell.css`, `--motion-ease`: a critically damped
/// spring, `1 - (1 + wt)e^-wt`, settled at its end), the same samples, followed straight between them as CSS's
/// `linear()` does.
const EASE: [f32; 25] = [
    0.0, 0.0575, 0.1803, 0.3208, 0.4551, 0.5729, 0.6711, 0.7501, 0.8122, 0.8601, 0.8966, 0.924, 0.9445, 0.9596, 0.9708,
    0.9789, 0.9848, 0.9891, 0.9922, 0.9944, 0.996, 0.9972, 0.998, 0.9986, 1.0,
];

/// The curve at `t` (0 to 1).
fn ease(t: f32) -> f32 {
    let at = t.clamp(0.0, 1.0) * (EASE.len() - 1) as f32;
    let below = (at as usize).min(EASE.len() - 2);
    let within = at - below as f32;
    EASE[below] + (EASE[below + 1] - EASE[below]) * within
}

/// A value moving from one to another over a while, on the curve.
#[derive(Clone, Copy, Debug)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Tween {
    fn at(value: f32, now: Instant) -> Self {
        Self { from: value, to: value, start: now, duration: Duration::ZERO }
    }

    fn value(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return self.to;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.to - self.from) * ease(t)
    }

    /// Moves on to `to` over `duration`, from wherever it is now (a change of mind halfway goes on from there).
    fn aim(&mut self, to: f32, duration: Duration, now: Instant) {
        if to != self.to {
            *self = Self { from: self.value(now), to, start: now, duration };
        }
    }

    fn snap(&mut self, to: f32, now: Instant) {
        *self = Self::at(to, now);
    }
}

/// The page offset and horizontal and vertical scale in the captured frame
/// (`westplay_shared::page_place`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub left: f32,
    pub top: f32,
    pub squeeze: f32,
    pub stretch: f32,
}

impl From<PagePlace> for Placement {
    fn from(page: PagePlace) -> Self {
        Self {
            left: page.left as f32,
            top: page.top as f32,
            stretch: page.columns.max(1) as f32 / page.width.max(1) as f32,
            squeeze: page.rows.max(1) as f32 / page.height.max(1) as f32,
        }
    }
}

impl Placement {
    /// The frame's pixel at the page's (`x`, `y`).
    pub fn frame_point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.left + x * self.stretch, self.top + y * self.squeeze)
    }
}

/// The cursor's position in page pixels, scale, tone and press colour.
/// A tone of 0 is white and 1 is dark. An optional [`Area`] clips the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub tone: f32,
    pub press: f32,
    pub area: Option<Area>,
}

/// Where the cursor may be seen, as the page says (`cursorArea`): the CarPlay area, its corners round as its
/// black ones are, a little inside the frame's edge (page pixels). Owner 2026-11-03: the cursor goes under the
/// black corners at all times; and never on the frame's outermost pixels, which the game repeats into the screen's
/// rim (the Smart Dash's: a cursor in a corner lit its margin).
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub radius: f32,
}

/// The mouse in the page this turn, as the pointer has it (`pointer::Pointer::update`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouse {
    /// The player holds the interaction key: the mouse is in the page.
    pub active: bool,
    pub x: f32,
    pub y: f32,
    pub pressed: bool,
    /// Wheel counts taken for the site's page's own zoom (the right Ctrl held over it, `pointer::Pointer::update`):
    /// positive away from the player, larger. 0: none this turn, and the wheel went to the page to scroll.
    pub zoom: i32,
}

pub struct Cursor {
    active: bool,
    x: f32,
    y: f32,
    area: Option<Area>,
    scale: Tween,
    tone: Tween,
    press: Tween,
}

impl Cursor {
    pub fn new(now: Instant) -> Self {
        Self {
            active: false,
            x: 0.0,
            y: 0.0,
            area: None,
            scale: Tween::at(1.0, now),
            tone: Tween::at(0.0, now),
            press: Tween::at(0.0, now),
        }
    }

    /// Only an active interaction owns the cursor. Stationary holds and toggle mode stay visible.
    pub fn follow(&mut self, mouse: Mouse, now: Instant) {
        let entering = !self.active;
        self.active = mouse.active;
        if !self.active {
            return;
        }
        (self.x, self.y) = (mouse.x, mouse.y);
        let scale = if mouse.pressed { PRESSED_SCALE } else { 1.0 };
        let press = f32::from(u8::from(mouse.pressed));
        if entering {
            self.scale.snap(scale, now);
            self.press.snap(press, now);
        } else {
            self.scale.aim(scale, SHRINK, now);
            self.press.aim(press, COLOUR, now);
        }
    }

    /// Whether what's under the cursor is light, as the page says (it goes dark there).
    pub fn set_light(&mut self, light: bool, now: Instant) {
        self.tone.aim(f32::from(u8::from(light)), COLOUR, now);
    }

    /// Where it may be seen, as the page says (`None`: anywhere, before it says).
    pub fn set_area(&mut self, area: Option<Area>) {
        self.area = area;
    }

    /// Apply this screen's scale to the current animation without changing the hit point.
    pub fn look_for_page(&self, now: Instant, width: u32, height: u32) -> Option<Look> {
        let mut look = self.look(now)?;
        look.scale *= page_scale(width, height);
        Some(look)
    }

    /// Animation state before applying the current page's scale (`None`: not seen at all).
    pub fn look(&self, now: Instant) -> Option<Look> {
        self.active.then(|| Look {
            x: self.x,
            y: self.y,
            scale: self.scale.value(now),
            tone: self.tone.value(now),
            press: self.press.value(now),
            area: self.area,
        })
    }
}

/// A colour in sRGB (0 to 1) with its alpha, straight.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Colour {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

const fn white(a: f32) -> Colour {
    Colour { r: 1.0, g: 1.0, b: 1.0, a }
}

const fn black(a: f32) -> Colour {
    Colour { r: 0.0, g: 0.0, b: 0.0, a }
}

/// Between two colours, as CSS goes between them (premultiplied).
fn mix(from: Colour, to: Colour, t: f32) -> Colour {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let a = lerp(from.a, to.a);
    if a <= 0.0 {
        return black(0.0);
    }
    let channel = |x: f32, y: f32| lerp(x * from.a, y * to.a) / a;
    Colour { r: channel(from.r, to.r), g: channel(from.g, to.g), b: channel(from.b, to.b), a }
}

/// The cursor's colours at `look`'s tone and press (`shell.css`: `.cursor-dot`, `.pressed`, `.on-light`): its
/// fill, its ring, its shadow.
fn colours(look: &Look) -> (Colour, Colour, Colour) {
    let on_dark = mix(white(0.35), white(0.6), look.press);
    let on_light = mix(black(0.2), black(0.36), look.press);
    let fill = mix(on_dark, on_light, look.tone);
    let ring = white(0.98);
    let shadow = mix(black(0.35), black(0.18), look.tone);
    (fill, ring, shadow)
}

/// How much of a shadow's colour is seen `outside` page pixels past the dot's edge (negative: under it), its
/// blur's Gaussian `sigma`: a straight edge blurred, as CSS blurs a shadow.
fn shadow_at(outside: f32, sigma: f32) -> f32 {
    // The normal distribution's tail (Abramowitz and Stegun's 7.1.26 for erf, ample for a soft shadow).
    let erf = |x: f32| {
        let sign = x.signum();
        let x = x.abs();
        let t = 1.0 / (1.0 + 0.327_591_1 * x);
        let y = 1.0
            - (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_74) * t + 0.254_829_6)
                * t
                * (-x * x).exp();
        sign * y
    };
    0.5 * (1.0 - erf(outside / (sigma * std::f32::consts::SQRT_2)))
}

/// Draws the cursor with Direct2D onto the frame shared with the game, on the host's device.
pub struct Painter {
    factory: ID2D1Factory1,
    context: ID2D1DeviceContext,
    /// The shared frame as Direct2D draws on it (the context's target, held with it).
    _target: ID2D1Bitmap1,
}

impl Painter {
    /// A painter for `texture` (the shared frame: a render target, B8G8R8A8), on `gpu`'s device.
    pub fn new(gpu: &Gpu, texture: &ID3D11Texture2D) -> Result<Self> {
        // SAFETY: plain Direct2D calls on the host's live device and texture; every description is a local. The
        // factory is multithreaded: the device is shared with Windows' capture threads (`gpu`).
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let device = factory.CreateDevice(&gpu.device.cast::<IDXGIDevice>()?)?;
            let context = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let target = context.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&properties))?;
            context.SetTarget(&target);
            Ok(Self { factory, context, _target: target })
        }
    }

    /// Draws `look` over what the frame holds, the page where `placement` has it, its colours' light scaled by
    /// `light` as the frame's is (`brightness.rs`).
    pub fn draw(&self, look: &Look, placement: Placement, light: f32) -> Result<()> {
        let (fill, ring, shadow) = colours(look);
        let fill = lit(fill, light);
        let radius = RADIUS * look.scale;
        let down = SHADOW_DOWN * look.scale;
        let sigma = SHADOW_BLUR / 2.0 * look.scale;
        let centre = Vector2 { X: look.x, Y: look.y };
        let dot = D2D1_ELLIPSE { point: centre, radiusX: radius, radiusY: radius };
        // SAFETY: plain Direct2D calls on the live context and its target; brushes, geometries and layer
        // parameters are locals that live through the drawing.
        unsafe {
            let context = &self.context;
            context.BeginDraw();
            // Page pixels: the page where it is on the frame, squeezed into it.
            let Placement { left, top, squeeze, stretch } = placement;
            context.SetTransform(&Matrix3x2 { M11: stretch, M12: 0.0, M21: 0.0, M22: squeeze, M31: left, M32: top });
            // Clip the whole cursor to its area, under the black corners.
            let within = match look.area {
                Some(area) => Some(self.within(&area)?),
                None => None,
            };
            let mut whole = layer(within);
            context.PushLayer(&whole, None);

            // Its shadow, outside it only (CSS clips an outer shadow at its element): the dot's own shape
            // taken out of an area around it.
            let reach = REACH * look.scale;
            let around =
                D2D_RECT_F { left: look.x - reach, top: look.y - reach, right: look.x + reach, bottom: look.y + reach };
            let outside = self.outside(&around, &dot)?;
            let mut clipped = layer(Some(outside));
            context.PushLayer(&clipped, None);
            let edge = radius + 3.0 * sigma;
            let stops: Vec<D2D1_GRADIENT_STOP> = (0..=12)
                .map(|step| {
                    let at = edge * step as f32 / 12.0;
                    let alpha = shadow.a * shadow_at(at - radius, sigma);
                    D2D1_GRADIENT_STOP { position: at / edge, color: straight(black(alpha)) }
                })
                .collect();
            let stops = context.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
            )?;
            let gradient = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: Vector2 { X: look.x, Y: look.y + down },
                gradientOriginOffset: Vector2::default(),
                radiusX: edge,
                radiusY: edge,
            };
            let brush =
                context.CreateRadialGradientBrush(&gradient, None, &stops.cast::<ID2D1GradientStopCollection>()?)?;
            let spread = D2D1_ELLIPSE { point: gradient.center, radiusX: edge, radiusY: edge };
            context.FillEllipse(&spread, &brush);
            context.PopLayer();
            // The layer's mask is ours to let go of (the parameters hold it without dropping it).
            drop(std::mem::ManuallyDrop::take(&mut clipped.geometricMask));

            // The game can also be visible through transparent UI. Keep a black
            // outer edge and white inner edge independent of tone and brightness.
            let edge = context.CreateSolidColorBrush(&straight(black(0.92)), None)?;
            context.DrawEllipse(&dot, &edge, 6.0 * look.scale, None);
            // The dot, and its ring just inside its edge.
            let brush = context.CreateSolidColorBrush(&straight(fill), None)?;
            context.FillEllipse(&dot, &brush);
            let width = RING * look.scale;
            let rim = D2D1_ELLIPSE { point: centre, radiusX: radius - width / 2.0, radiusY: radius - width / 2.0 };
            let brush = context.CreateSolidColorBrush(&straight(ring), None)?;
            context.DrawEllipse(&rim, &brush, width, None);

            context.PopLayer();
            drop(std::mem::ManuallyDrop::take(&mut whole.geometricMask));
            context.SetTransform(&Matrix3x2::identity());
            context.EndDraw(None, None)
        }
    }

    /// `area` as a shape: its rectangle, its corners round.
    fn within(&self, area: &Area) -> Result<ID2D1Geometry> {
        let rect = D2D_RECT_F { left: area.left, top: area.top, right: area.right, bottom: area.bottom };
        let rounded = D2D1_ROUNDED_RECT { rect, radiusX: area.radius.max(0.0), radiusY: area.radius.max(0.0) };
        // SAFETY: a plain Direct2D geometry call on a local description.
        unsafe { self.factory.CreateRoundedRectangleGeometry(&rounded)?.cast() }
    }

    /// `area` with the `dot` taken out of it.
    fn outside(&self, area: &D2D_RECT_F, dot: &D2D1_ELLIPSE) -> Result<ID2D1Geometry> {
        // SAFETY: plain Direct2D geometry calls; the sink is closed before the geometry is used.
        unsafe {
            let area = self.factory.CreateRectangleGeometry(area)?;
            let dot = self.factory.CreateEllipseGeometry(dot)?;
            let path: ID2D1PathGeometry = self.factory.CreatePathGeometry()?.cast()?;
            let sink: ID2D1GeometrySink = path.Open()?;
            area.CombineWithGeometry(&dot, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &sink)?;
            sink.Close()?;
            path.cast()
        }
    }
}

/// A layer clipped to `mask` if given.
fn layer(mask: Option<ID2D1Geometry>) -> D2D1_LAYER_PARAMETERS1 {
    D2D1_LAYER_PARAMETERS1 {
        contentBounds: D2D_RECT_F { left: f32::MIN, top: f32::MIN, right: f32::MAX, bottom: f32::MAX },
        geometricMask: std::mem::ManuallyDrop::new(mask),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: Matrix3x2::identity(),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    }
}

/// Direct2D's colour for `colour`, its alpha straight (Direct2D's brushes and gradients premultiply themselves).
/// `colour` with its light scaled by `light` (`brightness.rs`).
fn lit(colour: Colour, light: f32) -> Colour {
    if light >= 1.0 {
        return colour;
    }
    let dim = |value: f32| crate::brightness::dimmed(value, light);
    Colour { r: dim(colour.r), g: dim(colour.g), b: dim(colour.b), a: colour.a }
}

fn straight(colour: Colour) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: colour.r, g: colour.g, b: colour.b, a: colour.a }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mouse(x: f32, y: f32, pressed: bool) -> Mouse {
        Mouse { active: true, x, y, pressed, zoom: 0 }
    }

    #[test]
    fn follows_apples_curve() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!((ease(0.5) - 0.9445).abs() < 1e-4);
        // Straight between two samples, and always on its way.
        assert!((ease(1.0 / 48.0) - 0.0575 / 2.0).abs() < 1e-4);
        assert!((0..100).all(|i| ease(i as f32 / 100.0) <= ease((i + 1) as f32 / 100.0)));
    }

    #[test]
    fn visibility_tracks_interaction_even_when_stationary_and_on_immediate_reentry() {
        let start = Instant::now();
        let later = start + Duration::from_secs(60);
        let mut cursor = Cursor::new(start);
        assert!(cursor.look(start).is_none());
        let held = mouse(100.0, 50.0, true);
        cursor.follow(held, start);
        assert!(cursor.look(start).is_some());
        cursor.follow(mouse(100.0, 50.0, false), later);
        assert!(cursor.look(later).is_some());
        cursor.follow(Mouse::default(), later);
        assert!(cursor.look(later).is_none());
        cursor.follow(mouse(31.0, 70.0, false), later);
        let back = cursor.look(later).unwrap();
        assert_eq!((back.x, back.y, back.scale, back.press), (31.0, 70.0, 1.0, 0.0));
    }

    #[test]
    fn shrinks_while_pressed_and_goes_dark_over_light() {
        let start = Instant::now();
        let mut cursor = Cursor::new(start);
        cursor.follow(mouse(10.0, 10.0, false), start);
        cursor.follow(mouse(10.0, 10.0, true), start);
        cursor.set_light(true, start);
        let later = start + Duration::from_millis(300);
        let look = cursor.look(later).unwrap();
        assert!((look.scale - PRESSED_SCALE).abs() < 1e-3);
        assert!((look.tone - 1.0).abs() < 1e-2 && (look.press - 1.0).abs() < 1e-2);
        let (fill, ring, _) = colours(&look);
        assert!(fill.r < 0.01 && (fill.a - 0.36).abs() < 0.01, "{fill:?}");
        assert_eq!(ring, white(0.98));
    }

    #[test]
    fn a_page_on_a_buss_glass_has_its_points_where_its_glass_is_on_the_frame() {
        // The whole frame, laid out 1280 x 793 (squeezed 720 / 793): straight down, squeezed.
        let whole = Placement { left: 0.0, top: 0.0, stretch: 1.0, squeeze: 720.0 / 793.0 };
        assert_eq!(whole.frame_point(100.0, 793.0), (100.0, 720.0));
        // Oyuncuyusbis' tablet's glass (`westplay_shared::page_place`): the page's corner at (27, 15) on the frame,
        // its 744 rows on 690.
        let tablet = Placement { left: 27.0, top: 15.0, stretch: 1.0, squeeze: 690.0 / 744.0 };
        assert_eq!(tablet.frame_point(0.0, 0.0), (27.0, 15.0));
        let (x, y) = tablet.frame_point(1226.0, 744.0);
        assert!((x - 1253.0).abs() < 1e-3 && (y - 705.0).abs() < 1e-3, "{x}, {y}");
    }

    #[test]
    fn colours_mix_as_css_mixes_them() {
        // Halfway between white and clear black: white, half as seen (premultiplied, not grey).
        let half = mix(white(1.0), black(0.0), 0.5);
        assert_eq!((half.r, half.a), (1.0, 0.5));
        // The page's own colours at rest.
        let rest = Look { x: 0.0, y: 0.0, scale: 1.0, tone: 0.0, press: 0.0, area: None };
        let (fill, ring, shadow) = colours(&rest);
        assert_eq!((fill, ring, shadow), (white(0.35), white(0.98), black(0.35)));
    }

    #[test]
    fn follows_each_pages_short_edge_without_accumulating_scale() {
        let now = Instant::now();
        let mut cursor = Cursor::new(now);
        assert!(cursor.look_for_page(now, 1280, 720).is_none());
        cursor.follow(mouse(210.0, 350.0, false), now);
        for (width, height, diameter) in [
            (1280, 720, 44.0),
            (720, 1520, 44.0),
            (1280, 960, 44.0 * 4.0 / 3.0),
            (960, 1280, 44.0 * 4.0 / 3.0),
            (600, 1280, 44.0 * 5.0 / 6.0),
            (1280, 400, 33.0),
            (1280, 1280, 66.0),
            (1280, 720, 44.0),
        ] {
            let look = cursor.look_for_page(now, width, height).unwrap();
            assert!((2.0 * RADIUS * look.scale - diameter).abs() < 0.001, "{width}x{height}");
            assert_eq!((look.x, look.y), (210.0, 350.0));
        }
    }

    #[test]
    fn page_scale_and_press_share_the_same_centre() {
        let start = Instant::now();
        let mut cursor = Cursor::new(start);
        cursor.follow(mouse(480.0, 640.0, false), start);
        let rest = cursor.look_for_page(start, 960, 1280).unwrap();
        cursor.follow(mouse(480.0, 640.0, true), start);
        let pressed = cursor.look_for_page(start + SHRINK, 960, 1280).unwrap();
        assert!((pressed.scale - rest.scale * PRESSED_SCALE).abs() < 0.001);
        assert_eq!((pressed.x, pressed.y), (rest.x, rest.y));
        cursor.follow(mouse(480.0, 640.0, false), start + SHRINK);
        let released = cursor.look_for_page(start + SHRINK * 2, 960, 1280).unwrap();
        assert!((released.scale - rest.scale).abs() < 0.001);
    }

    #[test]
    fn portrait_cursor_is_round_without_moving_the_hit_point() {
        let p = Placement { left: 0.0, top: 0.0, squeeze: 720.0 / 1280.0, stretch: 1280.0 / 600.0 };
        let (x, y) = p.frame_point(300.0, 640.0);
        assert!((x - 640.0).abs() < 0.001 && (y - 360.0).abs() < 0.001);
        assert!((p.stretch * 600.0 / 1280.0 - p.squeeze * 1280.0 / 720.0).abs() < 0.0001);
    }

    /// The real drawing, on this PC's GPU: the cursor over a dark and a light half, at rest, pressed and dark,
    /// the page squeezed as a tall page is; the pixels read back and saved as a picture (WESTPLAY_CURSOR_PNG,
    /// else the temporary folder's westplay-cursor.png) to look at.
    #[test]
    #[ignore = "draws on the GPU"]
    fn draws_as_the_pages_cursor_looked() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
            D3D11_MAPPED_SUBRESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
            D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        let (width, height) = (400u32, 160u32);
        let gpu = Gpu::new(None).unwrap();
        // The left half dark (20), the right light (235).
        let pixels: Vec<u8> = (0..height)
            .flat_map(|_| (0..width).flat_map(|x| if x < width / 2 { [20, 20, 20, 255] } else { [235, 235, 235, 255] }))
            .collect();
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial =
            D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
        let (mut texture, mut staging) = (None, None);
        // SAFETY: plain Direct3D calls on the test's own device; the descriptions and pixels are locals.
        unsafe { gpu.device.CreateTexture2D(&desc, Some(&initial), Some(&mut texture)).unwrap() };
        let texture = texture.unwrap();
        let painter = Painter::new(&gpu, &texture).unwrap();
        // A page 1.25 times the frame's height: squeezed to 0.8, the dot drawn 0.8 as tall.
        let squeeze = 0.8;
        let at =
            |x: f32, scale: f32, tone: f32, press: f32| Look { x, y: 80.0 / squeeze, scale, tone, press, area: None };
        let placement = Placement { left: 0.0, top: 0.0, squeeze, stretch: 1.0 };
        painter.draw(&at(100.0, 1.0, 0.0, 0.0), placement, 1.0).unwrap();
        painter.draw(&at(240.0, PRESSED_SCALE, 1.0, 1.0), placement, 1.0).unwrap();
        painter.draw(&at(330.0, 1.0, 1.0, 0.0), placement, 1.0).unwrap();
        // In its area only: a cursor at the frame's top left corner, its area round there (radius 40), 2 in.
        let corner = Area { left: 2.0, top: 2.0, right: 398.0, bottom: 158.0 / squeeze, radius: 40.0 };
        painter
            .draw(&Look { x: 8.0, y: 8.0 / squeeze, area: Some(corner), ..at(0.0, 1.0, 0.0, 0.0) }, placement, 1.0)
            .unwrap();

        // Simulate an unseen game map with a dark/light boundary through the hotspot.
        let map = Area { radius: 0.0, ..corner };
        painter.draw(&Look { area: Some(map), ..at(200.0, 1.0, 0.0, 0.0) }, placement, 1.0).unwrap();

        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut read = vec![0u8; (width * height * 4) as usize];
        // SAFETY: the staging copy is the test's own, mapped for reading and unmapped after; rows are copied
        // within the mapped pitch.
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut staging)).unwrap();
            let staging = staging.unwrap();
            gpu.context.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            for row in 0..height as usize {
                let from = (mapped.pData as *const u8).add(row * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(from, read[row * width as usize * 4..].as_mut_ptr(), width as usize * 4);
            }
            gpu.context.Unmap(&staging, 0);
        }
        let grey = |x: u32, y: u32| read[((y * width + x) * 4) as usize];
        let path = std::env::var_os("WESTPLAY_CURSOR_PNG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("westplay-cursor.png"));
        let rgba: Vec<u8> = read.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        image::save_buffer(&path, &rgba, width, height, image::ColorType::Rgba8).unwrap();
        println!("saved {}", path.display());

        // Far from it: untouched.
        assert_eq!(grey(390, 10), 235);
        // The cursor in the corner: nothing outside its area (the frame's edge, the round corner's outside), its
        // dot drawn inside it.
        assert_eq!((grey(0, 0), grey(1, 8), grey(8, 1), grey(4, 4)), (20, 20, 20, 20));
        assert!(grey(24, 14) > 40, "the dot within its area: {}", grey(24, 14));
        assert!(grey(179, 80) > 180, "light ring over the dark map");
        assert!(grey(223, 80) < 85, "dark outline over the light map");
        // Its middle at rest, white at 0.35 over 20: about 101.
        let middle = grey(100, 80);
        assert!((95..=108).contains(&middle), "rest middle {middle}");
        // Its ring, white at 0.98, one pixel inside the edge (22 page pixels: across, unsqueezed).
        let ring = grey(100 + 21, 80);
        assert!(ring > 180, "ring {ring}");
        assert!(grey(330 + 21, 80) > 225, "white inner ring over a bright page");
        assert!(grey(330 + 23, 80) < 85, "dark outer ring over a bright page");
        // Dark over light: black at 0.2 over 235, about 188.
        let dark = grey(330, 80);
        assert!((180..=196).contains(&dark), "dark middle {dark}");
        // Its shadow under it, darker than above it, and none under the dot's own middle.
        let (below, above) = (grey(330, 80 + 22 + 3), grey(330, 80 - 22 - 3));
        assert!(below < above && above <= 235, "shadow below {below}, above {above}");
        // Squeezed: as tall as 0.8 of its width (17.6 of 22 frame pixels): inside at 16 down, outside at 19.
        assert!(grey(100, 80 + 16) > 60, "inside the squeezed dot");
        assert!(grey(100, 80 + 19) < 40, "past the squeezed dot");
    }

    #[test]
    fn its_shadow_softens_past_its_edge() {
        assert!((shadow_at(0.0, 8.0) - 0.5).abs() < 1e-3);
        assert!(shadow_at(-24.0, 8.0) > 0.99);
        assert!(shadow_at(24.0, 8.0) < 0.01);
        assert!(shadow_at(4.0, 8.0) < shadow_at(2.0, 8.0));
    }
}
