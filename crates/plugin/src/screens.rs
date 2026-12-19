//! In-cabin screen takeover.
//!
//! The WestPlay mod (`westplay_setup::game_mod`, built from the player's own game) patches the game's GPS UI scripts: each draws one full-screen
//! image, the *screen texture* of its layout (B8G8R8A8 sRGB, one mip), as the top layer of the script's
//! "screen on" group. The game renders it like any other UI image, through its own render-target pooling,
//! post-processing, flipping and mip generation, and switches the screen on and off with the truck's
//! electrics.
//!
//! Every fixed layout (`crates/shared/screens/`) has its own texture, [`SCREEN_WIDTH`] wide and
//! [`SCREEN_HEIGHT`] plus the layout's slot high, so its size tells which kind of screen the game is
//! drawing; we publish that for the app, which picks its screen profile by it. Each frame page is
//! [`SCREEN_WIDTH`] x [`SCREEN_HEIGHT`]. Adaptive receivers use padded width and height to identify their glass.
//!
//! We never touch the game's render targets; we only keep the screen texture filled: when the game binds it
//! to draw a screen, we copy its page from the newest app frame into it first.
//!
//! Portable displays (tablet and both phone orientations) can show their layout's texture on the model itself, drawn
//! in the game's 3D pass rather than into a screen's render target. Every screen texture is also known by the view
//! the game makes of it ([`on_view_created`]), and found among the views the game binds by that view's address
//! alone, whatever the target: the tablet's only so, a truck screen's too. When WestPlay is switched off, the app is
//! not running, or the truck isn't one WestPlay supports on this screen (most trucks share the stock one),
//! it is made fully transparent, so the game's original screen shows through.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

use westplay_shared::receiver::{Receiver, Registry};
use westplay_shared::{
    PARKING_MARK_HEIGHT, PARKING_MARK_WIDTH,
    CAB_MARK_HEIGHT, CAB_MARK_WIDTH, SCREEN_HEIGHT, SCREEN_WIDTH, TABLET, TRUCK_SUPPORTED,
    TRUCK_UNSUPPORTED, portable_layout, screen_layout_for_texture, screen_supported,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Resource,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use crate::frame::{Frame, FrameSource};
use crate::{bridge, log};

/// Screen textures the game has not drawn for this many frames are released (it reloads them e.g. when
/// the truck changes; we hold references, so without this they would accumulate).
const STALE_AFTER_FRAMES: u64 = 600;

/// A replacement shared texture can reuse the previous sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contents {
    Initial,
    Black,
    Transparent,
    Page { generation: u32, version: u64, top: u32 },
}

/// One loaded instance of the screen texture.
struct ScreenTexture {
    texture: ID3D11Texture2D,
    layout: usize,
    height: u32,
    contents: Contents,
    last_used: u64,
}

#[derive(Default)]
struct State {
    screens: Vec<ScreenTexture>,
    frames: FrameSource,
    /// All-zero texture copied in while WestPlay is off, as high as the highest screen texture.
    transparent: Option<ID3D11Texture2D>,
    /// The device `frames` and `transparent` were made on (its address; 0 before any).
    device: usize,
}

impl State {
    /// Makes `device` (its address) the one this state's textures belong to: if the game has a new one (it
    /// recreated it), the old device's textures are let go, to be made again on the new one (a copy between
    /// two devices' textures is undefined). Holding them keeps the old device alive, so its address can't
    /// come back as the new one's meanwhile. Returns whether it changed.
    fn adopt_device(&mut self, device: usize) -> bool {
        if self.device == device {
            return false;
        }
        self.device = device;
        self.frames = FrameSource::default();
        self.transparent = None;
        true
    }
}

struct Shared(State);
// SAFETY: its COM pointers are only used on the game's render thread, and only through the mutex it's kept in.
unsafe impl Send for Shared {}

static STATE: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared(State::default())));
/// Whether the bound render target looks like a screen UI target (worth inspecting the bound textures).
static CURRENT_IS_CANDIDATE: AtomicBool = AtomicBool::new(false);
/// Current game frame, advanced by `on_frame`.
static FRAME: AtomicU64 = AtomicU64::new(0);
/// The SDK reports truck changes outside the render pass. Retire unused views on the next present.
static RECHECK_VIEWS: AtomicBool = AtomicBool::new(false);
/// Whether a screen the game draws is WestPlay's in the truck the player is in (`screen_supported`): the stock
/// GPS screen is shared by trucks WestPlay doesn't support. False until a screen is drawn.
static ON_SUPPORTED_TRUCK: AtomicBool = AtomicBool::new(false);
/// The frame a screen of WestPlay's in this truck was last drawn in (0: none since the truck changed). The
/// tablet is drawn beside the truck's own screen, which isn't WestPlay's there: the truck is WestPlay's while
/// either was drawn lately, not by whichever was drawn last.
static SUPPORTED_DRAWN: AtomicU64 = AtomicU64::new(0);
/// Whether the log has said this truck's screen isn't WestPlay's (once a truck: `truck_changed`).
static UNSUPPORTED_SAID: AtomicBool = AtomicBool::new(false);
/// Whether the log has said the cab's mark is drawn in this truck (once a truck: `truck_changed`): so whether the
/// camera system goes by it here, not by the tablet (which, a hookup on a dashboard set's toy spot, is drawn from
/// outside the cab too).
static CAB_MARK_SAID: AtomicBool = AtomicBool::new(false);
/// Whether the tablet stays blank in this truck (`westplay_shared::tablet_apart_file`: owner 2026-10-26, a hookup any
/// vehicle's set takes, kept from showing in those it mustn't), as the truck changes.
static TABLET_BLANK: AtomicBool = AtomicBool::new(false);
/// One controller per vehicle. Remember both real screens across camera cuts.
static CONTROLLER: LazyLock<Mutex<Controller>> = LazyLock::new(|| Mutex::new(Controller::default()));
/// A bus's parking camera only covers the controller on the vehicle's own screen.
static TABLET_TOOK_BUS: AtomicBool = AtomicBool::new(false);
/// The frame any screen of WestPlay's layouts (WestPlay's or not) was last drawn in, in this truck (0: none since the
/// truck changed).
static ANY_SCREEN_DRAWN: AtomicU64 = AtomicU64::new(0);
/// The frame the cab began being drawn with the electrics on and no such screen (0: it isn't).
static CAB_WITHOUT_SCREEN: AtomicU64 = AtomicU64::new(0);
/// How long the cab is drawn with the electrics on and no screen of WestPlay's layouts before its truck counts as
/// not WestPlay's (frames: a screen starts with the electrics in a frame or two).
const NO_SCREEN_FRAMES: u64 = 120;
/// How lately (frames) a screen of WestPlay's was drawn for the truck to still be WestPlay's when another is.
const SUPPORTED_LATELY: u64 = 30;

/// Keep the stock fast path for the common case. A larger installation
/// can have arbitrarily many views, kept in KEPT and checked on overflow.
const KEPT_VIEWS: usize = 8;
static OVERFLOW: AtomicBool = AtomicBool::new(false);
static VIEW_ADDRESSES: [AtomicUsize; KEPT_VIEWS] = [const { AtomicUsize::new(0) }; KEPT_VIEWS];

/// A view of a screen texture, held (a reference of ours: its address can't be another's while kept), its texture
/// and its layout.
struct KeptView {
    view: ID3D11ShaderResourceView,
    texture: ID3D11Texture2D,
    height: u32,
    layout: usize,
}

struct KeptViews(Vec<KeptView>);
// SAFETY: as `Shared`: used on the game's render thread, through the mutex.
unsafe impl Send for KeptViews {}

static KEPT: LazyLock<Mutex<KeptViews>> = LazyLock::new(|| Mutex::new(KeptViews(Vec::new())));

fn kept_views() -> std::sync::MutexGuard<'static, KeptViews> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The render target last set ([`target_said`]: width, height and format; 0: none), for the log.
static CURRENT_TARGET: AtomicU64 = AtomicU64::new(0);
/// Whether the log has said a truck's screen was drawn into a target WestPlay doesn't look in (once a truck:
/// `truck_changed`).
static OTHER_TARGET_SAID: AtomicBool = AtomicBool::new(false);

/// A render target's width, height and format in one number, for [`CURRENT_TARGET`].
fn target_said(desc: &D3D11_TEXTURE2D_DESC) -> u64 {
    (desc.Width as u64 & 0xffff) << 32 | (desc.Height as u64 & 0xffff) << 16 | (desc.Format.0 as u64 & 0xffff)
}

/// Whether the truck's screen is one WestPlay shows on (see [`ON_SUPPORTED_TRUCK`]).
pub fn on_supported_truck() -> bool {
    ON_SUPPORTED_TRUCK.load(Ordering::Acquire)
}

/// The player is in another truck (or the game told its truck again): whether WestPlay is on its screen is
/// known again only once the game draws a screen of WestPlay's in it. Until then, holding the interaction
/// key takes nothing from the game (a player's log, 2026-10-21: in a Mercedes Actros after a DAF 2021, the
/// key still took the mouse).
pub fn truck_changed(id: &str) {
    RECHECK_VIEWS.store(true, Ordering::Release);
    // The vehicles the tablet stays blank in, as setup last wrote them beside the mod (none: none). A truck with
    // no id (the game says one now and then while the player stays in theirs, as under TruckersMP, 2026-10-26)
    // leaves it as it was.
    if !id.is_empty() {
        let file = westplay_shared::tablet_apart_file(crate::game_id());
        let path = crate::log::log_dir().parent().map(|dir| dir.join(file));
        let marks =
            path.and_then(|path| std::fs::read_to_string(path).ok()).map(|text| westplay_shared::read_marks(&text));
        let blank = marks.is_some_and(|marks| westplay_shared::vehicle_marked(id, &marks));
        if blank && !TABLET_BLANK.load(Ordering::Acquire) {
            log!("tablet: kept blank in this truck");
        }
        TABLET_BLANK.store(blank, Ordering::Release);
        let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
        let changed = controller.vehicle != id;
        *controller = Controller { vehicle: id.to_owned(), ..Controller::default() };
        // Keep a known stock tablet across a repeated SDK report at ignition.
        if changed && let Some(bridge) = bridge::get() {
            bridge.plugin.screen_layout.store(0, Ordering::Release);
        }
        TABLET_TOOK_BUS.store(false, Ordering::Release);
    }
    SUPPORTED_DRAWN.store(0, Ordering::Release);
    UNSUPPORTED_SAID.store(false, Ordering::Release);
    CAB_MARK_SAID.store(false, Ordering::Release);
    OTHER_TARGET_SAID.store(false, Ordering::Release);
    ANY_SCREEN_DRAWN.store(0, Ordering::Release);
    CAB_WITHOUT_SCREEN.store(0, Ordering::Release);
    if let Some(bridge) = bridge::get() {
        bridge.plugin.truck_supported.store(0, Ordering::Release);
    }
    if ON_SUPPORTED_TRUCK.swap(false, Ordering::AcqRel) {
        log!("screen: another truck, WestPlay's screen not seen in it yet");
    }
}

fn state() -> std::sync::MutexGuard<'static, Shared> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called at the start of `OMSetRenderTargets*`.
///
/// # Safety
/// From the `OMSetRenderTargets*` hooks, with the game's arguments, on its render thread.
pub unsafe fn on_set_render_targets(count: u32, views: *const *mut c_void) {
    // SAFETY: the game's own arguments to `OMSetRenderTargets` (the caller's contract).
    unsafe {
        let target = first_target(count, views);
        let candidate = target.as_ref().is_some_and(is_screen_target);
        // Render passes can alternate formats hundreds of times per frame. Only report a
        // nonstandard target when it actually draws a screen (in refresh_kept).
        CURRENT_IS_CANDIDATE.store(candidate, Ordering::Relaxed);
        CURRENT_TARGET.store(target.as_ref().map_or(0, target_said), Ordering::Relaxed);
    }
}

/// Called at the start of `PSSetShaderResources`, before the textures are bound. If the game is about
/// to draw the screen texture, refresh it with the newest app frame.
///
/// # Safety
/// From the `PSSetShaderResources` hook, with the game's arguments, on its render thread.
pub unsafe fn on_set_shader_resources(context: *mut c_void, count: u32, views: *const *mut c_void) {
    // SAFETY: the game's own arguments to `PSSetShaderResources` (the caller's contract): `count` views (checked
    // for a sane number), each a live view or null, and its live context.
    unsafe {
        if views.is_null() || count == 0 || count > 128 {
            return;
        }
        let views = std::slice::from_raw_parts(views, count as usize);
        if VIEW_ADDRESSES.iter().any(|address| address.load(Ordering::Relaxed) != 0) {
            refresh_kept(context, views);
        }
        if !CURRENT_IS_CANDIDATE.load(Ordering::Relaxed) {
            return;
        }
        for view in views {
            // A kept view's texture was refreshed by its address, whatever the target.
            if is_kept(*view) {
                continue;
            }
            let Some(view) = ID3D11ShaderResourceView::from_raw_borrowed(view) else { continue };
            let Ok(resource) = view.GetResource() else { continue };
            let Ok(texture) = resource.cast::<ID3D11Texture2D>() else { continue };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            if is_cab_mark(&desc) {
                cab_drawn();
                continue;
            }
            if is_parking_mark(&desc) {
                parking_drawn();
                continue;
            }
            if let Some(layout) = screen_layout(&desc)
                && let Some(context) = ID3D11DeviceContext::from_raw_borrowed(&context)
            {
                refresh(context, texture, desc.Height, layout);
            }
        }
    }
}

#[derive(Default)]
struct Controller {
    vehicle: String,
    owner: Option<usize>,
    primary: Option<usize>,
    tablets: Vec<usize>,
    fallback: Option<usize>,
    managed: bool,
}

impl Controller {
    /// Revalidate the standby screens too. They can become active again
    /// without being drawn when the user changes the preference.
    fn configure(&mut self, registry: &Registry) -> bool {
        let changed = self.managed != registry.managed();
        if changed {
            self.managed = registry.managed();
            self.primary = None;
            self.fallback = None;
        }
        self.tablets.retain(|&layout| {
            Receiver::from_index(layout).is_none_or(|r| registry.contains(r) && registry.is_tablet(r))
        });
        for slot in [&mut self.primary, &mut self.fallback] {
            if let Some(r) = slot.and_then(Receiver::from_index)
                && (!registry.contains(r) || registry.is_tablet(r))
            {
                *slot = None;
            }
        }
        if let Some(owner) = self.owner
            && self.primary != self.owner && self.fallback != self.owner && !self.tablets.contains(&owner)
        {
            self.owner = None;
            return true;
        }
        changed && self.owner.is_none()
    }

    /// A released view is evidence of removal. Merely looking away is not.
    fn forget(&mut self, layout: usize) {
        self.tablets.retain(|&screen| screen != layout);
        for slot in [&mut self.primary, &mut self.fallback] {
            if *slot == Some(layout) {
                *slot = None;
            }
        }
    }

    /// A registered mirror can be the only installed accessory. Always
    /// yield to a real controller or tablet, even when it draws later.
    fn observe(&mut self, layout: usize, tablet: bool, tablet_first: bool) -> bool {
        if tablet {
            // Reorder only on installation. Keep backups when the player
            // turns away or changes the preference while outside the cab.
            if !self.tablets.contains(&layout) {
                self.tablets.push(layout);
                self.tablets.sort_unstable_by_key(|&screen| tablet_priority(screen));
            }
        } else if portable_layout(layout) {
            self.fallback.get_or_insert(layout);
        } else if !self.managed || Receiver::from_index(layout).is_some() {
            self.primary.get_or_insert(layout);
        }
        // Give the preferred screen a complete first pass before falling
        // back. A preferred screen drawn later can still take over.
        let preferred = if tablet_first { !self.tablets.is_empty() } else { self.primary.is_some() };
        if self.owner.is_some() || preferred {
            self.select(tablet_first);
        }
        self.owner == Some(layout)
    }

    fn select(&mut self, tablet_first: bool) {
        let portable = self.tablets.first().copied();
        self.owner = if tablet_first {
            portable.or(self.primary)
        } else {
            self.primary.or(portable)
        }
        .or(self.fallback);
    }

    /// Original WestPlay has two mutually exclusive groups. Separate
    /// textures change the glass dimensions, never which group is active.
    fn shows(&self, tablet: bool) -> bool {
        self.owner.is_some() && tablet == (self.owner == self.tablets.first().copied())
    }
}

/// Use the visible page ratio, never the padded texture dimensions. The
/// bundled GPS tablets are at most 16:9 and the landscape phones are wider.
/// Break ties by the stable screen code, independent of load and draw order.
fn tablet_priority(layout: usize) -> (u8, u64, u32) {
    let code = westplay_shared::screen_code(layout);
    let tablet = westplay_shared::tablet_layout();
    if layout == tablet {
        return (0, 0, code);
    }
    let Some(receiver) = Receiver::from_index(layout) else {
        return (4, 0, code); // Legacy GPS without a measured screen.
    };
    let page = receiver.place();
    let (w, h) = (u64::from(page.width), u64::from(page.height));
    let class = if w < h { 3 } else if w * 9 > h * 16 { 2 } else { 1 };
    let delta = (w * u64::from(westplay_shared::page_height(tablet))).abs_diff(h * u64::from(SCREEN_WIDTH));
    (class, delta * 1_000_000 / h, code)
}

fn is_tablet(layout: usize, registry: Option<&Registry>) -> bool {
    match Receiver::from_index(layout) {
        Some(r) => registry.is_some_and(|rules| rules.is_tablet(r)),
        None => portable_layout(layout),
    }
}

// Models can bind a live screen texture in the accessory configurator.
// Blank it before the preview can claim control.
fn accessory_preview(tablet: bool, adaptive: bool, paused: bool) -> bool {
    (tablet || adaptive) && paused
}

fn publish_owner(bridge: &westplay_shared::Bridge, owner: Option<usize>) {
    let published = owner.map_or(0, westplay_shared::screen_code);
    if bridge.plugin.screen_layout.swap(published, Ordering::AcqRel) != published {
        log!("screen layout: {}", owner.and_then(westplay_shared::layout_id).unwrap_or("none"));
    }
    if !owner.is_some_and(portable_layout) {
        TABLET_TOOK_BUS.store(false, Ordering::Release);
    }
    if owner.is_none() {
        // The last screen can be removed without another refresh. Release
        // input to the game even when no new draw can update this flag.
        ON_SUPPORTED_TRUCK.store(false, Ordering::Release);
    }
}

/// The texture describes its geometry, never its authority. Even a valid
/// address must be registered for this exact vehicle before touching its pixels.
fn accepted(receiver: Receiver, registry: Option<&Registry>, vehicle: &str) -> bool {
    registry.is_some_and(|r| r.applies_to(vehicle) && r.contains(receiver))
}

/// Whether a screen of WestPlay's, last drawn in frame `drawn` (0: none since the truck changed), was drawn
/// lately at `frame`.
fn drawn_lately(drawn: u64, frame: u64) -> bool {
    drawn != 0 && frame.saturating_sub(drawn) <= SUPPORTED_LATELY
}

/// The game made a view (`view`) of `resource`: kept if it's a screen texture (the tablet's or a truck screen's),
/// to be known by its address wherever the game binds it. The tablet is drawn in the 3D pass, never into a screen
/// target. A truck's screen is drawn into one, but not always one [`is_screen_target`] takes, it seems: a player's
/// log (2026-10-27, Scania S under TruckersMP, a 1920 x 1080 game with 2880 x 2160 targets of its own) had it go
/// unrefreshed for 14 minutes after the game ran again from its menu, frozen on its last picture while the
/// dashboard's mark beside it was seen all along; [`refresh_kept`] says the target if so.
///
/// # Safety
/// From the `CreateShaderResourceView` hook, with the resource the game gave and the live view it just made.
pub unsafe fn on_view_created(resource: *mut c_void, view: *mut c_void) {
    // SAFETY: the game's own resource and the view the device just made of it (the caller's contract), both live
    // in this call; the view kept is a reference of ours.
    unsafe {
        let Some(resource) = ID3D11Resource::from_raw_borrowed(&resource) else { return };
        let Ok(texture) = resource.cast::<ID3D11Texture2D>() else { return };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        let Some(layout) = screen_layout(&desc) else { return };
        let Some(view) = ID3D11ShaderResourceView::from_raw_borrowed(&view) else { return };
        let id = westplay_shared::layout_id(layout).unwrap_or("unknown");
        let mut kept = kept_views();
        kept.0.push(KeptView { view: view.clone(), texture, height: desc.Height, layout });
        if let Some(slot) = VIEW_ADDRESSES.iter().find(|address| address.load(Ordering::Acquire) == 0) {
            slot.store(view.as_raw() as usize, Ordering::Release);
        } else {
            OVERFLOW.store(true, Ordering::Release);
        }
        if id == TABLET {
            log!("tablet: its screen texture's view made ({} kept)", kept.0.len());
        } else {
            log!("screen: {id} {}x{} texture view made ({} kept)", desc.Width, desc.Height, kept.0.len());
        }
    }
}

/// Whether `view` (an address the game binds) is one of the kept views.
fn is_kept(view: *mut c_void) -> bool {
    !view.is_null()
        && (VIEW_ADDRESSES.iter().any(|address| address.load(Ordering::Relaxed) == view as usize)
            || (OVERFLOW.load(Ordering::Acquire) && kept_views().0.iter().any(|v| v.view.as_raw() == view)))
}

/// Each screen texture refreshed whose kept view is one of `views` (the game's, about to be bound).
///
/// # Safety
/// As [`on_set_shader_resources`]: the game's live context, and its views' addresses.
unsafe fn refresh_kept(context: *mut c_void, views: &[*mut c_void]) {
    // SAFETY: the views are only compared by address; the textures refreshed are ours (held), on the game's live
    // context (the caller's contract).
    unsafe {
        for &bound in views.iter().filter(|view| is_kept(**view)) {
            let found = kept_views()
                .0
                .iter()
                .find(|kept| kept.view.as_raw() == bound)
                .map(|kept| (kept.texture.clone(), kept.height, kept.layout));
            let Some((texture, height, layout)) = found else { continue };
            // A truck's screen drawn into a target WestPlay didn't look in before: said once a truck, with the target.
            if !portable_layout(layout)
                && !CURRENT_IS_CANDIDATE.load(Ordering::Relaxed)
                && !OTHER_TARGET_SAID.swap(true, Ordering::AcqRel)
            {
                let target = CURRENT_TARGET.load(Ordering::Relaxed);
                log!(
                    "screen: {} drawn into a {}x{} target (format {}), not a screen target's: refreshed by its view",
                    westplay_shared::layout_id(layout).unwrap_or("unknown"),
                    target >> 32,
                    (target >> 16) & 0xffff,
                    target & 0xffff
                );
            }
            let Some(context) = ID3D11DeviceContext::from_raw_borrowed(&context) else { return };
            refresh(context, texture, height, layout);
        }
    }
}

/// Lets go of the kept views the game holds no more (only ours left), their slots free again.
fn release_views() {
    let mut kept = kept_views();
    let released: Vec<_> = kept.0.extract_if(.., |kept| {
        // SAFETY: our own reference to the view keeps it live: its count read by taking one more and giving it
        // back (IUnknown's first slots, as every COM object's).
        let others = unsafe {
            let raw = kept.view.as_raw();
            let vtable = *(raw as *const *const windows::core::IUnknown_Vtbl);
            ((*vtable).AddRef)(raw);
            ((*vtable).Release)(raw) > 1
        };
        if !others {
            let id = westplay_shared::layout_id(kept.layout).unwrap_or("unknown");
            if id == TABLET {
                log!("tablet: a view of its screen let go");
            } else {
                log!("screen: a view of {id}'s texture let go");
            }
        }
        !others
    }).collect();
    for old in &released {
        if !kept.0.iter().any(|view| view.layout == old.layout) {
            CONTROLLER.lock().unwrap_or_else(|e| e.into_inner()).forget(old.layout);
        }
    }
    for (index, slot) in VIEW_ADDRESSES.iter().enumerate() {
        slot.store(kept.0.get(index).map_or(0, |v| v.view.as_raw() as usize), Ordering::Release);
    }
    OVERFLOW.store(kept.0.len() > KEPT_VIEWS, Ordering::Release);
    // A layout can have several views, and a new vehicle can reuse it. Only
    // evict the exact texture whose last view is gone, not its replacement.
    let unused: Vec<_> = released.iter().map(|old| old.texture.as_raw())
        .filter(|&ptr| !kept.0.iter().any(|v| v.texture.as_raw() == ptr)).collect();
    drop(kept);
    if !unused.is_empty() {
        state().0.screens.retain(|s| !unused.contains(&s.texture.as_raw()));
    }
    // The final COM releases run outside both locks.
    drop(released);
}

/// # Safety
/// On the game's render thread, with its live context and a screen texture of its.
unsafe fn refresh(context: &ID3D11DeviceContext, texture: ID3D11Texture2D, height: u32, layout: usize) {
    // SAFETY: the game's live context and screen texture (the caller's contract); copies stay within both
    // textures (whole frames, or the box of the screen's height).
    unsafe {
        let frame = FRAME.load(Ordering::Relaxed);
        let bridge = bridge::get();
        let truck = bridge.and_then(|b| b.plugin.truck.read());
        let vehicle = truck.as_ref().map_or("", |t| t.id.as_str());
        let registry = bridge.and_then(|b| b.host.receivers.read()).filter(|r| r.applies_to(vehicle));
        if let Some(rules) = &registry
            && CONTROLLER.lock().unwrap_or_else(|e| e.into_inner()).configure(rules)
            && let Some(bridge) = bridge
        {
            publish_owner(bridge, None);
        }
        let receiver = Receiver::from_index(layout);
        if receiver.is_some_and(|r| !accepted(r, registry.as_ref(), vehicle)) {
            // A missing snapshot can be a concurrent update. Only act on a
            // confirmed revocation, and only for a texture we actually painted.
            if registry.is_some() {
                state().0.revoke(context, &texture);
            }
            return;
        }
        let mut state = state();
        let state = &mut state.0;
        let index = match state.screens.iter().position(|s| s.texture.as_raw() == texture.as_raw()) {
            Some(index) => index,
            None => {
                let id = westplay_shared::layout_id(layout).unwrap_or("unknown");
                log!("screen texture loaded: {id} ({} in use)", state.screens.len() + 1);
                state.screens.push(ScreenTexture { texture, layout, height, contents: Contents::Initial, last_used: frame });
                state.screens.len() - 1
            }
        };
        let screen = &mut state.screens[index];
        screen.last_used = frame;

        let Ok(device) = screen.texture.GetDevice() else { return };
        if state.adopt_device(device.as_raw() as usize) && state.device != 0 {
            log!("screens: on device {:#x}", state.device);
        }
        let screen = &mut state.screens[index];
        // A transparent layer would expose the native gauges behind the welcome.
        if westplay_shared::cluster_layout(layout) {
            let mode = bridge.filter(|_| bridge::host_alive()).map_or(0, |b| b.host.cluster_enabled.load(Ordering::Acquire));
            if mode == westplay_shared::CLUSTER_STARTUP_MASK {
                screen.blackout(context);
            } else {
                let latest = if mode == 1 { state.frames.update(&device, context, frame) } else { None };
                screen.present(context, &device, &mut state.transparent, latest);
            }
            // The truck's own: the cluster's script is the mod's (its page, or with the setting off its
            // transparent image), so this truck is WestPlay's — said for the app, whose companion called one not
            // WestPlay's where only the cluster is.
            SUPPORTED_DRAWN.store(frame.max(1), Ordering::Release);
            if let Some(bridge) = bridge::get() {
                bridge.plugin.truck_supported.store(TRUCK_SUPPORTED, Ordering::Release);
            }
            return;
        }
        let portable = portable_layout(layout);
        let tablet = is_tablet(layout, registry.as_ref());
        if accessory_preview(tablet, receiver.is_some(), crate::telemetry::paused()) {
            if tablet && receiver.is_some() {
                screen.blackout(context);
            } else {
                screen.present(context, &device, &mut state.transparent, None);
            }
            return;
        }
        let adaptive = receiver.is_some();
        let supported = adaptive || truck.as_ref().map_or_else(on_supported_truck, |t| screen_supported(layout, t.id.as_str()));
        // The exclusion list belongs to the original tablet group.
        let here = supported && !(tablet && TABLET_BLANK.load(Ordering::Acquire));
        let tablet_first = bridge.is_some_and(|b| b.host.tablet_first.load(Ordering::Acquire) != 0);
        let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
        let previous = controller.owner;
        let controls = here && controller.observe(layout, tablet, tablet_first);
        if (controls || previous != controller.owner) && let Some(bridge) = bridge {
            publish_owner(bridge, controller.owner);
        }
        let ready = controller.owner.is_some();
        let visible = here && controller.shows(tablet);
        let portable_owner = controller.owner.is_some_and(portable_layout);
        drop(controller);
        if westplay_shared::bus_layout(layout) && portable_owner && !TABLET_TOOK_BUS.swap(true, Ordering::AcqRel) {
            if let Some(bridge) = bridge::get() {
                bridge.plugin.parking_frame.store(0, Ordering::Release);
            }
        }
        let tablet_took = TABLET_TOOK_BUS.load(Ordering::Acquire);
        let lately = drawn_lately(SUPPORTED_DRAWN.load(Ordering::Acquire), frame);
        if here {
            SUPPORTED_DRAWN.store(frame.max(1), Ordering::Release);
        }
        let supported = ready && (here || lately);
        let was = ON_SUPPORTED_TRUCK.swap(supported, Ordering::AcqRel);
        ANY_SCREEN_DRAWN.store(frame.max(1), Ordering::Release);
        // Said for the app (the companion says a truck isn't WestPlay's): WestPlay's once a screen of WestPlay's has
        // been drawn in it at all (the tablet, left out as the player looks away from it, beside a truck's own screen
        // that isn't WestPlay's), until the truck changes.
        if let Some(bridge) = bridge::get() {
            let ever = SUPPORTED_DRAWN.load(Ordering::Acquire) != 0;
            let said = if here || ever { TRUCK_SUPPORTED } else { TRUCK_UNSUPPORTED };
            bridge.plugin.truck_supported.store(said, Ordering::Release);
        }
        // Said once a truck (or as it stops being WestPlay's): a truck first seen unsupported was said nothing
        // (a player's Actros MP4, 2026-10-24: the log never said why WestPlay didn't show).
        if !here && !supported && (was || !UNSUPPORTED_SAID.swap(true, Ordering::AcqRel)) {
            let truck = truck.map(|truck| truck.id.as_str().to_owned()).unwrap_or_default();
            log!("screen: {} isn't WestPlay's in {truck}, the game's own shows", westplay_shared::layout_id(layout).unwrap_or("unknown"));
        }
        // Passing None clears the previous overlay, revealing the vehicle's
        // navigation or leaving an idle tablet blank. Keep observing both.
        let enabled = visible && bridge.is_some_and(|b| b.host.screen_enabled.load(Ordering::Acquire) == 1);
        let latest = if enabled { state.frames.update(&device, context, frame) } else { None };
        screen.present(context, &device, &mut state.transparent, latest);

        if let Some(bridge) = bridge::get() {
            let plugin = &bridge.plugin;
            // A tablet can be drawn through the windscreen. Only the dashboard
            // mark or the interior screen proves the camera is inside in that case.
            let tablet_out = portable && (CAB_MARK_SAID.load(Ordering::Acquire) || tablet_took);
            if here && !tablet_out {
                plugin.screen_frame.store(plugin.heartbeat.load(Ordering::Relaxed), Ordering::Release);
            }
        }
    }
}

impl State {
    /// # Safety
    /// Called on the render thread with a texture bound to this context.
    unsafe fn revoke(&mut self, context: &ID3D11DeviceContext, texture: &ID3D11Texture2D) {
        let Some(screen) = self.screens.iter_mut().find(|s| s.texture.as_raw() == texture.as_raw()) else { return };
        if !matches!(screen.contents, Contents::Page { .. } | Contents::Black) {
            return;
        }
        // SAFETY: retained textures belong to their original device. A new
        // device cannot use the transparent source from a previous device.
        unsafe {
            if let Ok(device) = texture.GetDevice()
                && self.device == device.as_raw() as usize
            {
                screen.present(context, &device, &mut self.transparent, None);
            }
        }
    }
}

impl ScreenTexture {
    /// Cover the gauges during startup, or the phone's white accessory preview.
    /// The next normal draw restores the selected page or the native display.
    ///
    /// # Safety
    /// The context and this cluster or adaptive tablet belong to the same live device.
    unsafe fn blackout(&mut self, context: &ID3D11DeviceContext) {
        if self.contents == Contents::Black {
            return;
        }
        const WIDTH: u32 = SCREEN_WIDTH + 1;
        const HEIGHT: u32 = westplay_shared::MAX_FIXED_TEXTURE_HEIGHT;
        const _: () = assert!(HEIGHT > SCREEN_HEIGHT);
        static BLACK: LazyLock<Vec<u32>> = LazyLock::new(|| vec![0xff00_0000; (WIDTH * HEIGHT) as usize]);
        let (right, bottom) = if westplay_shared::cluster_layout(self.layout) {
            (SCREEN_WIDTH, self.height)
        } else {
            (WIDTH, SCREEN_HEIGHT + 1)
        };
        let area = D3D11_BOX { right, bottom, back: 1, ..Default::default() };
        // SAFETY: the fixed cluster fits the source height. An adaptive screen
        // adds one row and column for filtering. Both use the same row pitch.
        unsafe {
            context.UpdateSubresource(&self.texture, 0, Some(&area), BLACK.as_ptr().cast(), WIDTH * 4, 0);
        }
        self.contents = Contents::Black;
    }

    /// # Safety
    /// The context, screen, cached source and frame must belong to this device.
    /// The frame holds one controller page and one cluster page.
    unsafe fn present(
        &mut self,
        context: &ID3D11DeviceContext,
        device: &ID3D11Device,
        transparent: &mut Option<ID3D11Texture2D>,
        latest: Option<Frame<'_>>,
    ) {
        // SAFETY: the caller supplies live resources on the same device.
        unsafe {
            if let Some(frame) = latest {
                let top = if westplay_shared::cluster_layout(self.layout) { SCREEN_HEIGHT } else { 0 };
                let contents = Contents::Page { generation: frame.generation, version: frame.version, top };
                if self.contents != contents {
                    let adaptive = Receiver::from_index(self.layout).is_some();
                    copy_frame(context, &self.texture, self.height, frame.texture, top, adaptive);
                    self.contents = contents;
                }
            } else if self.contents != Contents::Transparent {
                if transparent.is_none() {
                    *transparent = create_transparent(device);
                }
                if let Some(blank) = transparent.as_ref() {
                    let area = D3D11_BOX {
                        left: 0,
                        top: 0,
                        front: 0,
                        right: SCREEN_WIDTH + u32::from(Receiver::from_index(self.layout).is_some()),
                        bottom: self.height,
                        back: 1,
                    };
                    context.CopySubresourceRegion(&self.texture, 0, 0, 0, 0, blank, 0, Some(&area));
                    self.contents = Contents::Transparent;
                }
            }
        }
    }
}

/// Copies an app frame ([`SCREEN_WIDTH`] x [`SCREEN_HEIGHT`]) into a screen texture of the given height,
/// repeating the frame's bottom row in the texture's extra rows.
///
/// # Safety
/// As [`refresh`]: live textures of the game's device, `height` the screen texture's.
unsafe fn copy_frame(
    context: &ID3D11DeviceContext,
    screen: &ID3D11Texture2D,
    height: u32,
    frame: &ID3D11Texture2D,
    top: u32,
    adaptive: bool,
) {
    // SAFETY: the destination holds the full frame. Adaptive receivers also have at least one extra row and column.
    unsafe {
        let page = D3D11_BOX { left: 0, top, front: 0, right: SCREEN_WIDTH, bottom: top + SCREEN_HEIGHT, back: 1 };
        context.CopySubresourceRegion(screen, 0, 0, 0, 0, frame, 0, Some(&page));
        let bottom_row = D3D11_BOX {
            left: 0,
            top: top + SCREEN_HEIGHT - 1,
            front: 0,
            right: SCREEN_WIDTH,
            bottom: top + SCREEN_HEIGHT,
            back: 1,
        };
        if adaptive {
            // Linear filtering may reach one texel beyond either UV edge. Extrude
            // both edges, including their common corner, but skip unused padding.
            let column = D3D11_BOX { left: SCREEN_WIDTH - 1, ..page };
            let corner = D3D11_BOX { left: SCREEN_WIDTH - 1, ..bottom_row };
            context.CopySubresourceRegion(screen, 0, SCREEN_WIDTH, 0, 0, frame, 0, Some(&column));
            context.CopySubresourceRegion(screen, 0, 0, SCREEN_HEIGHT, 0, frame, 0, Some(&bottom_row));
            context.CopySubresourceRegion(screen, 0, SCREEN_WIDTH, SCREEN_HEIGHT, 0, frame, 0, Some(&corner));
            return;
        }
        for row in SCREEN_HEIGHT..height {
            context.CopySubresourceRegion(screen, 0, 0, row, 0, frame, 0, Some(&bottom_row));
        }
    }
}

/// # Safety
/// The game's live device, on its render thread.
unsafe fn create_transparent(device: &ID3D11Device) -> Option<ID3D11Texture2D> {
    // SAFETY: the game's live device (the caller's contract); `zeros` covers the whole texture and lives
    // through the call.
    unsafe {
        // Cover all written texels, including the adaptive filter border.
        let height = westplay_shared::MAX_FIXED_TEXTURE_HEIGHT.max(westplay_shared::receiver::MAX_HEIGHT);
        let width = SCREEN_WIDTH + 1;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let zeros = vec![0u8; (width * height * 4) as usize];
        let initial = D3D11_SUBRESOURCE_DATA {
            pSysMem: zeros.as_ptr() as *const c_void,
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        match device.CreateTexture2D(&desc, Some(&initial), Some(&mut texture)) {
            Ok(()) => texture,
            Err(e) => {
                log!("cannot create transparent screen texture: {e}");
                None
            }
        }
    }
}

/// If this is a WestPlay screen texture as the game loads it from the mod: the index of its layout.
fn screen_layout(desc: &D3D11_TEXTURE2D_DESC) -> Option<usize> {
    // A matching size alone does not make another renderer's target or
    // an immutable texture a valid CopySubresourceRegion destination.
    if desc.MipLevels != 1 || desc.ArraySize != 1 || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        || desc.SampleDesc.Count != 1 || desc.Usage != D3D11_USAGE_DEFAULT
        || desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 == 0
        || desc.BindFlags & D3D11_BIND_RENDER_TARGET.0 as u32 != 0
    {
        return None;
    }
    screen_layout_for_texture(desc.Width, desc.Height)
}

/// Whether a texture is the cab's mark (`westplay_shared::CAB_MARK_WIDTH`): in the mod's file format, at its size.
fn is_cab_mark(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    desc.MipLevels == 1
        && desc.ArraySize == 1
        && desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        && desc.Width == CAB_MARK_WIDTH
        && desc.Height == CAB_MARK_HEIGHT
}

/// Whether a texture is the parking camera's mark (`westplay_shared::PARKING_MARK_WIDTH`): in the mod's file format,
/// at its size.
fn is_parking_mark(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    desc.MipLevels == 1
        && desc.ArraySize == 1
        && desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
        && desc.Width == PARKING_MARK_WIDTH
        && desc.Height == PARKING_MARK_HEIGHT
}

/// The parking camera's mark drawn: the game's camera over WestPlay's screen, this frame, said for the app (whose
/// screen takes no clicks under it). Logged as it starts showing, after a while without. Not once the tablet has
/// taken WestPlay over in a bus: the camera shows on the bus's own screen then, not over WestPlay.
fn parking_drawn() {
    if TABLET_TOOK_BUS.load(Ordering::Acquire) {
        return;
    }
    let Some(bridge) = bridge::get() else { return };
    let plugin = &bridge.plugin;
    let frame = plugin.heartbeat.load(Ordering::Relaxed);
    let last = plugin.parking_frame.swap(frame, Ordering::AcqRel);
    if !westplay_shared::parking_camera_shown(last, frame) {
        log!("screen: the parking camera shown over WestPlay's screen");
    }
}

/// The cab's mark drawn into a dashboard's screen: the camera in the cab, this frame, said for the app.
fn cab_drawn() {
    let Some(bridge) = bridge::get() else { return };
    let plugin = &bridge.plugin;
    plugin.cab_frame.store(plugin.heartbeat.load(Ordering::Relaxed), Ordering::Release);
    if !CAB_MARK_SAID.swap(true, Ordering::AcqRel) {
        log!("cab: the dashboard's mark drawn: the camera in the cab is told by it");
    }
    // A truck with no screen of WestPlay's layouts at all (a mod truck's own GPS screen): its cab drawn a while with
    // the electrics on (with them off, no screen is drawn in any truck) and no such screen, not WestPlay's.
    let frame = FRAME.load(Ordering::Relaxed);
    let electrics = plugin.telemetry.read().is_some_and(|telemetry| telemetry.electric_enabled);
    // Never once a screen of WestPlay's has been drawn in this truck (its tablet, looked away from).
    if !electrics
        || SUPPORTED_DRAWN.load(Ordering::Acquire) != 0
        || drawn_lately(ANY_SCREEN_DRAWN.load(Ordering::Acquire), frame)
    {
        CAB_WITHOUT_SCREEN.store(0, Ordering::Release);
        return;
    }
    let since = CAB_WITHOUT_SCREEN.load(Ordering::Acquire);
    if since == 0 {
        CAB_WITHOUT_SCREEN.store(frame.max(1), Ordering::Release);
    } else if frame.saturating_sub(since) > NO_SCREEN_FRAMES
        && plugin.truck_supported.swap(TRUCK_UNSUPPORTED, Ordering::AcqRel) != TRUCK_UNSUPPORTED
    {
        log!("screen: no screen of WestPlay's layouts in this truck: not WestPlay's");
    }
}

/// Screen UI targets are small single-sample RGBA8 render targets that can also be sampled.
fn is_screen_target(desc: &D3D11_TEXTURE2D_DESC) -> bool {
    let rt_and_srv = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
    desc.BindFlags & rt_and_srv == rt_and_srv
        && desc.ArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.Width <= 2048
        && desc.Height <= 2048
        && (desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB || desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM)
}

/// # Safety
/// As [`on_set_render_targets`].
unsafe fn first_target(count: u32, views: *const *mut c_void) -> Option<D3D11_TEXTURE2D_DESC> {
    // SAFETY: the game's arguments (the caller's contract): at least one view when `count` is set (checked).
    unsafe {
        if views.is_null() || count == 0 || count > 8 {
            return None;
        }
        let view = ID3D11RenderTargetView::from_raw_borrowed(&*views)?;
        let texture = view.GetResource().ok()?.cast::<ID3D11Texture2D>().ok()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        Some(desc)
    }
}

/// Called once per presented game frame.
pub fn on_frame(frame: u64) {
    FRAME.store(frame, Ordering::Relaxed);
    if RECHECK_VIEWS.swap(false, Ordering::AcqRel) || frame.is_multiple_of(300) {
        release_views();
    }
    // Resolve a fallback after the whole draw pass. Changes also take
    // effect while the selected screen is outside the current camera view.
    if let Some(bridge) = bridge::get() {
        let mut controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
        let previous = controller.owner;
        controller.select(bridge.host.tablet_first.load(Ordering::Acquire) != 0);
        if controller.owner != previous {
            publish_owner(bridge, controller.owner);
        }
    }
    if !frame.is_multiple_of(300) {
        return;
    }
    let mut state = state();
    let before = state.0.screens.len();
    state.0.screens.retain(|s| frame.saturating_sub(s.last_used) < STALE_AFTER_FRAMES);
    if state.0.screens.len() != before {
        log!("released {} unused screen textures, {} in use", before - state.0.screens.len(), state.0.screens.len());
        // None drawn for a while: not on WestPlay's screen any more, whatever truck this is.
        if state.0.screens.is_empty() {
            ON_SUPPORTED_TRUCK.store(false, Ordering::Release);
        }
    }
}

pub fn log_stats() {
    log!("screen textures in use: {}", state().0.screens.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_never_show_a_tablet_or_promote_an_adaptive_screen() {
        for (tablet, adaptive) in [(true, true), (true, false), (false, true)] {
            assert!(accessory_preview(tablet, adaptive, true));
            assert!(!accessory_preview(tablet, adaptive, false));
        }
        assert!(!accessory_preview(false, false, true));
    }

    #[test]
    fn never_paint_a_render_target_or_a_non_writable_texture_of_the_same_size() {
        let (width, height) = Receiver::new(16, 9, true).unwrap().texture();
        let screen = D3D11_TEXTURE2D_DESC {
            Width: width, Height: height, MipLevels: 1, ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default()
        };
        assert!(screen_layout(&screen).is_some());
        let mut other = screen;
        other.SampleDesc.Count = 4;
        assert!(screen_layout(&other).is_none());
        other = screen;
        other.Usage = D3D11_USAGE_IMMUTABLE;
        assert!(screen_layout(&other).is_none());
        other = screen;
        other.BindFlags |= D3D11_BIND_RENDER_TARGET.0 as u32;
        assert!(screen_layout(&other).is_none());
    }

    #[test]
    fn another_truck_is_not_on_westplays_screen_until_one_is_drawn_in_it() {
        ON_SUPPORTED_TRUCK.store(true, Ordering::Release);
        truck_changed("scania.s_2016");
        assert!(!on_supported_truck());
        // Told again with nothing to clear: still not.
        truck_changed("scania.s_2016");
        assert!(!on_supported_truck());
    }

    #[test]
    fn the_tablet_keeps_the_truck_westplays_beside_its_own_screen() {
        // The tablet drawn in frame 100; the truck's own screen (not WestPlay's) in the same frame, the next, or
        // half a second on at 60 fps: the truck is still WestPlay's.
        for frame in [100, 101, 130] {
            assert!(drawn_lately(100, frame), "{frame}");
        }
        // No tablet for longer (the camera outside, the tablet taken off), or none since the truck changed.
        assert!(!drawn_lately(100, 131));
        assert!(!drawn_lately(0, 10));
        // Drawn after it in the same frame order: as lately as can be.
        assert!(drawn_lately(101, 100));
    }

    #[test]
    fn only_explicit_addresses_on_the_current_vehicle_are_accepted() {
        let other = Receiver::from_index(Receiver::identify(1301, 750).unwrap()).unwrap();
        let mut registry = Registry::new(westplay_shared::FixedStr::new("vehicle.example"), true);
        let main = Receiver::new(16, 9, false).unwrap();
        registry.register(main.texture().into());
        assert!(!accepted(other, Some(&registry), "vehicle.example"));
        assert!(!accepted(main, None, "vehicle.example"));
        assert!(!accepted(main, Some(&registry), "vehicle.other"));
        assert!(accepted(main, Some(&registry), "vehicle.example"));
    }

    fn index(w: u32, h: u32, mirror: bool) -> usize {
        let (w, h) = Receiver::new(w, h, mirror).unwrap().texture();
        Receiver::identify(w, h).unwrap()
    }

    #[test]
    fn a_managed_mirror_works_alone_and_always_yields_to_a_declared_controller() {
        let main = index(3, 2, false);
        let portrait = index(8, 19, true);
        let landscape = index(19, 8, true);
        for prefer in [false, true] {
            let mut s = Controller { managed: true, ..Default::default() };
            assert!(!s.observe(0, false, prefer)); // A shared stock screen is not a receiver.
            s.select(prefer);
            assert_eq!(s.owner, None);
            assert!(!s.observe(portrait, false, prefer));
            s.select(prefer);
            assert_eq!(s.owner, Some(portrait));
            assert!(s.shows(false));
            for _ in 0..1000 {
                assert!(s.observe(main, false, prefer));
                for mirror in [portrait, landscape] {
                    assert!(!s.observe(mirror, false, prefer));
                    assert!(s.shows(false));
                }
                s.select(prefer);
                assert_eq!(s.owner, Some(main));
                assert!(!s.observe(index(1, 1, false), false, prefer));
                s.forget(main);
                s.select(prefer);
                assert_eq!(s.owner, Some(portrait));
            }
            s.forget(portrait);
            s.select(prefer);
            assert_eq!(s.owner, None);
        }
    }

    #[test]
    fn a_changed_declaration_replaces_only_a_revoked_owner() {
        let id = westplay_shared::FixedStr::new("vehicle.example");
        let mut registry = Registry::new(id, true);
        let a = Receiver::new(4, 3, false).unwrap();
        let b = Receiver::new(3, 4, false).unwrap();
        registry.register(a.texture().into());
        let mut s = Controller::default();
        assert!(s.configure(&registry));
        assert!(s.observe(index(4, 3, false), false, false));
        registry.register(b.texture().into());
        assert!(!s.configure(&registry));
        assert!(!s.observe(index(3, 4, false), false, false));
        registry = Registry::new(id, true);
        registry.register(b.texture().into());
        assert!(s.configure(&registry));
        assert!(s.observe(index(3, 4, false), false, false));
    }

    #[test]
    fn tablet_priority_is_live_and_stable_across_camera_cuts() {
        let fixed = westplay_shared::tablet_layout();
        let bundled = index(4, 3, true);
        let phone = index(9, 16, true);
        for managed in [false, true] {
            let main = if managed { index(3, 2, false) } else { 0 };
            let mut rules = Registry::new(westplay_shared::FixedStr::new("vehicle.example"), managed);
            rules.register_tablet(Receiver::from_index(bundled).unwrap().texture().into());
            rules.register(Receiver::from_index(phone).unwrap().texture().into());
            assert!(!is_tablet(phone, Some(&rules)));
            for tablet in [fixed, bundled] {
                assert!(is_tablet(tablet, Some(&rules)));
                let mut s = Controller { managed, ..Default::default() };
                assert!(!s.observe(main, false, true));
                s.select(true);
                assert_eq!(s.owner, Some(main)); // No tablet yet.
                assert!(s.observe(tablet, true, true));
                for _ in 0..1000 {
                    assert!(!s.observe(main, false, true));
                    assert!(!s.observe(phone, false, true));
                    s.select(true);
                    assert_eq!(s.owner, Some(tablet));
                }
                s.select(false); // No new draw required to switch back.
                assert_eq!(s.owner, Some(main));
                assert!(!s.observe(tablet, true, false));
                assert!(!s.observe(main, false, true));
                assert_eq!(s.owner, Some(tablet));
                s.forget(tablet);
                s.select(true);
                assert_eq!(s.owner, Some(main));
            }
        }
    }

    #[test]
    fn original_screen_groups_are_exclusive_in_either_order_and_change_live() {
        let fixed = westplay_shared::tablet_layout();
        let phone = index(9, 16, true);
        let secondary = index(19, 8, true);
        for (managed, main) in [(false, 0), (true, index(3, 2, false))] {
            for mut order in [[main, fixed, phone], [fixed, main, phone], [fixed, phone, main]] {
                for reversed in [false, true] {
                    if reversed {
                        order.reverse();
                    }
                    for first in [false, true] {
                        let mut s = Controller { managed, ..Default::default() };
                        assert!(!s.shows(false) && !s.shows(true));
                        for layout in order {
                            s.observe(layout, layout != main, first);
                        }
                        for prefer in [first, !first, first] {
                            s.select(prefer);
                            assert!(!s.observe(secondary, false, prefer));
                            assert_eq!(s.shows(false), !prefer);
                            assert_eq!(s.shows(true), prefer);
                            assert_eq!(s.owner, Some(if prefer { fixed } else { main }));
                        }
                        s.forget(fixed);
                        s.select(true);
                        assert_eq!(s.owner, Some(phone));
                        assert!(s.shows(true) && !s.shows(false));
                        assert!(s.observe(fixed, true, true));
                        assert!(!s.observe(phone, true, true));
                        assert_eq!(s.owner, Some(fixed));
                    }
                }
            }
        }
    }

    #[test]
    fn portable_control_follows_device_priority_even_if_the_backup_is_out_of_view() {
        let tablet = westplay_shared::tablet_layout();
        let wide = index(16, 10, true);
        let near = index(4, 3, true);
        let phone = index(19, 9, true);
        let tall = index(9, 19, true);
        let order = [tablet, near, wide, phone, tall];
        for mut draw in [order, [tall, wide, phone, tablet, near]] {
            for _ in 0..draw.len() {
                draw.rotate_left(1);
                let mut s = Controller::default();
                for &layout in draw.iter().chain(&draw) {
                    s.observe(layout, true, true);
                }
                s.observe(0, false, true);
                for screen in order {
                    s.select(false);
                    assert_eq!(s.owner, Some(0));
                    s.select(true);
                    assert_eq!(s.owner, Some(screen));
                    s.forget(screen);
                }
                s.select(true);
                assert_eq!(s.owner, Some(0));
            }
        }
    }

    #[test]
    fn the_tablet_yields_to_the_dashboard_and_returns_when_it_is_removed() {
        for tablet in [westplay_shared::tablet_layout(), index(9, 16, true)] {
            for (managed, main) in [(false, 0), (true, index(3, 2, false))] {
                let mut s = Controller { managed, ..Default::default() };
                assert!(!s.observe(tablet, true, false));
                s.select(false);
                assert!(s.shows(true));
                assert!(s.observe(main, false, false));
                assert!(!s.shows(true));
                assert!(s.shows(false));
                s.forget(main);
                s.select(false);
                assert!(s.shows(true));
                s.forget(tablet);
                s.select(false);
                assert!(!s.shows(true) && !s.shows(false));
            }
        }
    }

    #[test]
    fn an_unbundled_mirror_is_only_a_last_resort() {
        let tablet = westplay_shared::tablet_layout();
        for first in [false, true] {
            let phone = index(9, 16, true);
            let mut s = Controller::default();
            assert!(!s.observe(phone, false, first));
            s.select(first);
            assert_eq!(s.owner, Some(phone));
            assert!(s.observe(tablet, true, first));
            assert_eq!(s.observe(0, false, first), !first);
            assert!(!s.observe(phone, false, first));
            assert_eq!(s.owner, Some(if first { tablet } else { 0 }));
        }
    }

    #[test]
    fn a_revoked_tablet_role_is_not_restored_from_the_standby_screen() {
        let id = westplay_shared::FixedStr::new("vehicle.example");
        let main = index(3, 2, false);
        let tablet = index(4, 3, true);
        let mut rules = Registry::new(id, true);
        rules.register(Receiver::from_index(main).unwrap().texture().into());
        rules.register(Receiver::from_index(tablet).unwrap().texture().into());
        let mut s = Controller { managed: true, ..Default::default() };
        assert!(s.observe(main, false, false));
        assert!(!s.observe(tablet, true, false));
        assert!(!s.configure(&rules));
        s.select(true);
        assert_eq!(s.owner, Some(main));
    }

    #[test]
    fn a_real_truck_change_releases_the_controller_an_unnamed_one_doesnt() {
        CONTROLLER.lock().unwrap().owner = Some(100);
        truck_changed("");
        assert_eq!(CONTROLLER.lock().unwrap().owner, Some(100));
        truck_changed("scania.s_2016");
        assert_eq!(CONTROLLER.lock().unwrap().owner, None);
    }

    #[test]
    #[ignore = "uses Direct3D 11"]
    fn mirrors_copy_the_same_frame_including_the_last_texel() {
        use westplay_shared::{FRAME_HEIGHT, ScreenLayout};
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::*;

        // SAFETY: local D3D11 textures on one device, mapped only after the GPU
        // copy. All pointers are used within the lifetime of their buffers.
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).unwrap();
            let (device, context) = (device.unwrap(), context.unwrap());
            let height = FRAME_HEIGHT;
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: SCREEN_WIDTH, Height: height, MipLevels: 1, ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_TYPELESS, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default()
            };
            // Give each page a different colour and encode the pixel position
            // in the low bits so off-by-one copies and filter borders are visible.
            let size = SCREEN_WIDTH * SCREEN_HEIGHT;
            let pixels: Vec<_> = (0..SCREEN_WIDTH * height)
                .map(|i| 0xff000000 | ((i / size) << 20) | (i % size)).collect();
            let resized: Vec<_> = pixels.iter().map(|&p| p ^ 0x00800000).collect();
            let upload = |data: &[u32]| {
                let initial = D3D11_SUBRESOURCE_DATA {
                    pSysMem: data.as_ptr().cast(), SysMemPitch: SCREEN_WIDTH * 4, SysMemSlicePitch: 0,
                };
                let mut frame = None;
                device.CreateTexture2D(&desc, Some(&initial), Some(&mut frame)).unwrap();
                frame.unwrap()
            };
            let first = upload(&pixels);
            let second = upload(&resized);
            let main = index(7, 5, false);
            let square = index(1, 1, true);
            let portrait = index(9, 20, true);
            let tablet = westplay_shared::tablet_layout();
            let cluster = westplay_shared::cluster_layout_index();
            let outside = index(4, 3, true);
            for layout in [main, cluster, square, tablet, portrait, outside, index(32, 9, true)] {
                let receiver = Receiver::from_index(layout);
                (desc.Width, desc.Height) = receiver.map_or_else(
                    || (SCREEN_WIDTH, ScreenLayout::texture_height(layout)), Receiver::texture,
                );
                desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM_SRGB;
                assert_eq!(screen_layout(&desc), Some(layout));
                let (mut screen, mut staging) = (None, None);
                device.CreateTexture2D(&desc, None, Some(&mut screen)).unwrap();
                let screen = screen.unwrap();
                let mut state = State::default();
                state.adopt_device(device.as_raw() as usize);
                state.revoke(&context, &screen);
                assert!(state.transparent.is_none());
                let mut display = ScreenTexture {
                    texture: screen.clone(), layout, height: desc.Height, contents: Contents::Initial, last_used: 1,
                };
                let read = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, BindFlags: 0, ..desc
                };
                device.CreateTexture2D(&read, None, Some(&mut staging)).unwrap();
                let staging = staging.unwrap();
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                let rows = if receiver.is_some() { SCREEN_HEIGHT + 1 } else { desc.Height };
                let columns = SCREEN_WIDTH as usize + usize::from(receiver.is_some());
                // A new texture may reuse its predecessor's sequence.
                for (generation, version) in [(1, 1), (1, 1), (2, 1), (2, 2)] {
                    let (texture, expected) = if generation == 1 { (&first, &pixels) } else { (&second, &resized) };
                    let latest = Frame { texture, generation, version };
                    display.present(&context, &device, &mut state.transparent, Some(latest));
                    let source = u32::from(layout == cluster);
                    context.CopyResource(&staging, &screen);
                    context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
                    for y in 0..rows {
                        let row = (mapped.pData as *const u8).add((mapped.RowPitch * y) as usize).cast::<u32>();
                        let begin = (source * size + y.min(SCREEN_HEIGHT - 1) * SCREEN_WIDTH) as usize;
                        let end = begin + SCREEN_WIDTH as usize;
                        assert!(std::slice::from_raw_parts(row, SCREEN_WIDTH as usize) == &expected[begin..end],
                            "layout {layout}, page {source}, generation {generation}, version {version}, row {y}");
                        if receiver.is_some() {
                            assert_eq!(*row.add(SCREEN_WIDTH as usize), expected[end - 1]);
                        }
                    }
                    context.Unmap(&staging, 0);
                }

                if layout == cluster || receiver.is_some_and(|r| r.mirror) {
                    display.blackout(&context);
                    display.blackout(&context);
                    context.CopyResource(&staging, &screen);
                    context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
                    for y in 0..rows {
                        let row = (mapped.pData as *const u8).add((mapped.RowPitch * y) as usize).cast::<u32>();
                        assert!(std::slice::from_raw_parts(row, columns).iter().all(|&p| p == 0xff00_0000));
                    }
                    context.Unmap(&staging, 0);
                }
                // A profile can withdraw an address without unloading its DDS.
                state.screens.push(display);
                state.revoke(&context, &screen);
                assert_eq!(state.screens[0].contents, Contents::Transparent);
                context.CopyResource(&staging, &screen);
                context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
                for y in 0..rows {
                    let row = (mapped.pData as *const u8).add((mapped.RowPitch * y) as usize).cast::<u32>();
                    assert!(std::slice::from_raw_parts(row, columns).iter().all(|&p| p == 0));
                }
                context.Unmap(&staging, 0);
            }
        }
    }

    #[test]
    #[ignore = "uses Direct3D 11"]
    fn unloading_one_screen_keeps_the_new_vehicles_view_of_the_same_layout() {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::*;

        // SAFETY: every view and texture is made on the same local device. The test
        // holds the game's references until deliberately unloading each accessory.
        unsafe {
            let mut device = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None, D3D11_SDK_VERSION, Some(&mut device), None, None).unwrap();
            let device = device.unwrap();
            let (width, height) = Receiver::new(3, 4, true).unwrap().texture();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width, Height: height, MipLevels: 1, ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default()
            };
            let load = || {
                let mut texture = None;
                device.CreateTexture2D(&desc, None, Some(&mut texture)).unwrap();
                let texture = texture.unwrap();
                let mut view = None;
                device.CreateShaderResourceView(&texture, None, Some(&mut view)).unwrap();
                let view = view.unwrap();
                on_view_created(texture.as_raw(), view.as_raw());
                state().0.screens.push(ScreenTexture {
                    texture, layout: screen_layout(&desc).unwrap(), height, contents: Contents::Initial, last_used: 0,
                });
                view
            };
            let old = load();
            let replacement = load();
            let other_reference = old.clone();
            drop(old);
            release_views();
            assert_eq!(state().0.screens.len(), 2);
            drop(other_reference);
            release_views();
            assert_eq!(state().0.screens.len(), 1);
            assert!(is_kept(replacement.as_raw()));
            drop(replacement);
            release_views();
            assert!(state().0.screens.is_empty());
            assert!(kept_views().0.is_empty());
        }
    }

    #[test]
    fn says_a_targets_size_and_format_in_one_number() {
        // The player's log's 2880 x 2160 sRGB target, read back as the log line does.
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 2880,
            Height: 2160,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
            ..Default::default()
        };
        let said = target_said(&desc);
        assert_eq!((said >> 32, (said >> 16) & 0xffff, said & 0xffff), (2880, 2160, 29));
        assert!(!is_screen_target(&desc));
    }

    #[test]
    fn lets_the_old_devices_textures_go_when_the_game_has_a_new_device() {
        let mut state = State::default();
        assert!(state.adopt_device(0x1000));
        // The same device: kept.
        assert!(!state.adopt_device(0x1000));
        // A new one: everything made on the old one goes.
        state.frames = FrameSource::default();
        assert!(state.adopt_device(0x2000));
        assert_eq!(state.device, 0x2000);
        assert!(state.transparent.is_none());
    }
}
