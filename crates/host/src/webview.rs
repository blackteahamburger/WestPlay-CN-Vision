//! WebView2 rendered offscreen: hosted through a `CompositionController` into a Windows.UI.Composition
//! visual that is never attached to a window. Must be created and used on one STA thread that pumps
//! window messages.
//!
//! Every WebView of the thread renders onto one [`Stage`]: its visuals, in their order (the cabin page on
//! top, YouTube's player under it while it plays), make up the frame that is captured.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_COLOR, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED, CreateCoreWebView2EnvironmentWithOptions,
    ICoreWebView2, ICoreWebView2_2, ICoreWebView2_3, ICoreWebView2CompositionController, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2Controller3, ICoreWebView2Controller4, ICoreWebView2Environment,
    ICoreWebView2Environment3, ICoreWebView2ProcessFailedEventArgs,
    ICoreWebView2ProcessFailedEventArgs2,
    ICoreWebView2EnvironmentOptions, ICoreWebView2Settings2, ICoreWebView2Settings5, ICoreWebView2Settings6,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2CompositionControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler,
    ProcessFailedEventHandler,
    WebMessageReceivedEventHandler,
};
use windows::System::DispatcherQueueController;
use windows::UI::Composition::{Compositor, ContainerVisual, Visual};
use windows::Win32::Foundation::{E_POINTER, HWND, POINT, RECT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};
use windows_numerics::Vector2;

pub type Error = Box<dyn std::error::Error>;

/// Where the WebViews' hidden host windows are (both coordinates): beyond any monitor's (Windows parks
/// minimized windows there too).
const OFF_THE_DESKTOP: i32 = -32000;

/// The browser argument naming the GPU every WebView2 of this process draws on (graphics.rs), set before
/// the first is made: one browser shared by several WebViews takes one set of arguments.
static GPU_ARGUMENT: Mutex<Option<String>> = Mutex::new(None);

/// How often a page on the stage is drawn, a second, as Settings › Screen Refresh Rate sets it (0: as often as the
/// display draws it). Each page's own frames are held to it ([`OffscreenWebView::set_pace`]).
static STAGE_PACE: AtomicU32 = AtomicU32::new(0);

/// How often a page that isn't on the stage is drawn, a second: often enough that it shows the right thing soon
/// after it's asked for, few enough that a page left running unseen costs the GPU almost nothing (owner 2026-12-08:
/// 「隐藏页只按主程序屏幕帧率选项设置的帧率渲染，非活动页面降低渲染帧率小于等于10fps，但不要影响后台音频输出」).
pub const HIDDEN_PACE: u32 = 10;

/// The pages that are paced, whether each is on the stage, whether the screen's rate is its own to keep (the cab
/// page's, and the cluster's, whose maps draw a frame only as often as the host's comes — see `ui/src/cabin/maps/
/// frameCap.ts`), and whether the script that keeps it to its rate at every document of it has been put to it: a
/// change of the screen's rate reaches those shown ([`set_stage_pace`]).
type Paced = (u32, Rc<Cell<u32>>, Rc<Cell<bool>>, Rc<Cell<bool>>, Rc<Cell<bool>>, ICoreWebView2);
thread_local! {
    static PACES: RefCell<Vec<Paced>> = const { RefCell::new(Vec::new()) };
    static NEXT_PACE_ID: Cell<u32> = const { Cell::new(1) };
}

/// Sets the rate the stage's pages are drawn at, a second (Settings › Screen Refresh Rate; 0 for the display's
/// own): the pages on the stage follow now, the others at their own few frames a second.
pub fn set_stage_pace(fps: u32) {
    STAGE_PACE.store(fps, Ordering::Relaxed);
    PACES.with(|paces| {
        for (id, pace, shown, paced, own, webview) in paces.borrow().iter() {
            if shown.get() && !own.get() && pace.get() != fps {
                pace.set(fps);
                if !paced.replace(true) {
                    // SAFETY: the WebView is alive (its entry goes when it is dropped); the script is a local.
                    unsafe {
                        let _ = webview.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(PACE_INSTALL), None);
                    }
                }
                // SAFETY: the WebView is alive (its entry goes when it is dropped); the script is a local.
                unsafe { let _ = webview.ExecuteScript(&HSTRING::from(pace_script(fps)), None); };
                crate::log!("pac {id}: {fps} fps, on the stage (settings)");
            }
        }
    });
}

/// The rate the stage's pages are drawn at ([`set_stage_pace`]).
pub fn stage_pace() -> u32 {
    STAGE_PACE.load(Ordering::Relaxed)
}

/// The script that holds a page to `fps` frames a second (0: none): its `requestAnimationFrame` callbacks are run
/// together, at most that often, and a slow page's CSS animations are paused — drawn again and again for nothing,
/// unseen. Sound is untouched: the page stays running, and WebView2 still makes its frames, only fewer of them
/// change anything. (Holding the page instead, `set_drawn`, is what went silent with QQ Music.)
fn pace_script(fps: u32) -> String {
    format!("{PACE_INSTALL}\nwindow.__westplayPace({fps}, {})", fps != 0 && fps <= HIDDEN_PACE)
}

/// The script that makes a page ready to be paced before its own scripts run: at every document of it, the rate it
/// is given later ([`OffscreenWebView::set_pace`]) holds its frames.
const PACE_INSTALL: &str = r#"(() => {
  if (window.__westplayPace) return
  let fps = 0
  let next = 1
  let ticking = 0
  let flushes = 0
  let deferred = 0
  const pending = new Map()
  const raf = window.requestAnimationFrame.bind(window)
  const cancel = window.cancelAnimationFrame.bind(window)
  const flush = (now) => {
    flushes++
    const list = [...pending.entries()]
    pending.clear()
    for (const [, cb] of list) {
      try { cb(now) } catch (error) { console.error(error) }
    }
  }
  // On the display's own frames, never off them: a rate below them is frames skipped, not a timer of its own (a
  // timer beats against the display, and that shows as judder). The next frame is owed at `due`, a little early
  // (2 ms) so that frames arriving at the display's own rate are never skipped for being a hair short.
  let due = 0
  const tick = (now) => {
    ticking = 0
    const min = 1000 / fps
    if (now + 2 >= due) {
      flush(now)
      due += min
      if (due < now - min) due = now + min
    } else {
      // A page frame was owed but skipped: the map's zoom is as even as these are few (the page's meter says how
      // many came out of each line).
      deferred++
    }
    if (!ticking && pending.size) ticking = raf(tick)
  }
  window.requestAnimationFrame = (cb) => {
    if (!fps) return raf(cb)
    const id = next++
    pending.set(id, cb)
    if (!ticking) ticking = raf(tick)
    return id
  }
  window.cancelAnimationFrame = (id) => {
    if (pending.delete(id)) return
    cancel(id)
  }
  window.__westplayPace = (rate, still) => {
    fps = rate || 0
    due = 0
    if (!fps) {
      if (ticking) { cancel(ticking); ticking = 0 }
      if (pending.size) flush(performance.now())
    }
    let slow = document.getElementById('westplay-slow')
    if (still) {
      if (!slow) {
        slow = document.createElement('style')
        slow.id = 'westplay-slow'
        slow.textContent = '*, *::before, *::after { animation-play-state: paused !important; }'
        ;(document.head || document.documentElement).appendChild(slow)
      }
    } else if (slow) slow.remove()
  }
  // What the pacer did, for the page's own meter (frameMeter.ts) to put in its report: the rate held, the
  // frames run together, and those owed but skipped.
  window.__westplayPacing = () => ({ fps, flushes, deferred })
})()"#;

/// The WebView2 browser processes this process started (their ids), to wait for them to go before starting
/// WebView2 again with other arguments ([`wait_for_browsers`]), and to tell the companion window's own apart
/// ([`host_browsers`]).
static BROWSERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Keeps `webview`'s browser process among this process's ([`BROWSERS`]).
pub fn note_browser(webview: &ICoreWebView2) {
    let mut browser = 0;
    // SAFETY: a plain value written by the call.
    if unsafe { webview.BrowserProcessId(&mut browser) }.is_ok() && browser != 0 {
        let mut browsers = BROWSERS.lock().unwrap_or_else(|e| e.into_inner());
        if !browsers.contains(&browser) {
            browsers.push(browser);
        }
    }
}

impl OffscreenWebView {

    /// The WebView itself, for what only a browser's tab needs (safari.rs: its navigation's events).
    pub fn core(&self) -> &ICoreWebView2 {
        &self.webview
    }

    /// The colour shown where the page draws nothing (WestPlay's own pages: none, the game's screen through;
    /// a web page: white, as a browser's).
    pub fn set_background(&self, red: u8, green: u8, blue: u8) -> windows::core::Result<()> {
        // SAFETY: the controller is alive as long as `self`; a plain value.
        unsafe {
            self.controller.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                A: 255,
                R: red,
                G: green,
                B: blue,
            })
        }
    }

    /// The WebView's picture cut to its rectangle (`width` x `height`) with its bottom corners rounded by `radius` (0:
    /// not cut): a web page shown where the cab has round corners (Safari's, at the app's foot) shows nothing past them
    /// (owner 2026-11-08: a thin strip of the page showed round the corners, the cab's own there see-through).
    pub fn round_bottom_corners(&self, width: f32, height: f32, radius: f32) -> windows::core::Result<()> {
        if radius <= 0.0 {
            return self.root.SetClip(None::<&windows::UI::Composition::CompositionClip>);
        }
        let compositor = self.root.Compositor()?;
        let shape = compositor.CreateRoundedRectangleGeometry()?;
        // Its top corners above the picture (not shown): only the bottom ones round it.
        shape.SetOffset(Vector2 { X: 0.0, Y: -radius })?;
        shape.SetSize(Vector2 { X: width, Y: height + radius })?;
        shape.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
        let clip = compositor.CreateGeometricClipWithGeometry(&shape)?;
        self.root.SetClip(&clip)
    }

    /// The cookies this WebView's profile sends to `uri`, read (waiting for WebView2's answer).
    pub fn cookies(&self, uri: &str) -> Result<Vec<Cookie>, Error> {
        use webview2_com::GetCookiesCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_COOKIE_SAME_SITE_KIND, ICoreWebView2_2};
        // SAFETY: the WebView's own cookie manager, alive while it is.
        let manager = unsafe { self.webview.cast::<ICoreWebView2_2>()?.CookieManager()? };
        let uri = HSTRING::from(uri);
        let read: Rc<RefCell<Vec<Cookie>>> = Rc::default();
        let into = read.clone();
        GetCookiesCompletedHandler::wait_for_async_operation(
            // SAFETY: `uri` lives through the call; the handler is kept alive until WebView2 calls it.
            Box::new(move |handler| unsafe {
                manager.GetCookies(&uri, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, list| {
                error?;
                let Some(list) = list else { return Ok(()) };
                let text = |read: &dyn Fn(&mut PWSTR) -> windows::core::Result<()>| {
                    let mut value = PWSTR::null();
                    if read(&mut value).is_err() || value.is_null() {
                        return String::new();
                    }
                    CoTaskMemPWSTR::from(value).to_string()
                };
                let flag = |read: &dyn Fn(&mut windows::core::BOOL) -> windows::core::Result<()>| {
                    let mut value = windows::core::BOOL::default();
                    read(&mut value).is_ok() && value.as_bool()
                };
                // SAFETY: the list WebView2 handed over, read within its count; each cookie's strings CoTaskMem
                // (freed by `CoTaskMemPWSTR`), its other values plain.
                unsafe {
                    let mut count = 0;
                    list.Count(&mut count)?;
                    for at in 0..count {
                        let cookie = list.GetValueAtIndex(at)?;
                        let mut expires = 0.0;
                        let _ = cookie.Expires(&mut expires);
                        let mut same_site = COREWEBVIEW2_COOKIE_SAME_SITE_KIND::default();
                        let _ = cookie.SameSite(&mut same_site);
                        into.borrow_mut().push(Cookie {
                            name: text(&|value| cookie.Name(value)),
                            value: text(&|value| cookie.Value(value)),
                            domain: text(&|value| cookie.Domain(value)),
                            path: text(&|value| cookie.Path(value)),
                            expires,
                            http_only: flag(&|value| cookie.IsHttpOnly(value)),
                            secure: flag(&|value| cookie.IsSecure(value)),
                            session: flag(&|value| cookie.IsSession(value)),
                            same_site: same_site.0,
                        });
                    }
                }
                Ok(())
            }),
        )?;
        Ok(read.take())
    }

    /// Adds `cookies` to this WebView's profile (or updates them: the same name, domain and path).
    pub fn add_cookies(&self, cookies: &[Cookie]) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_COOKIE_SAME_SITE_KIND, ICoreWebView2_2};
        // SAFETY: the WebView's own cookie manager, alive while it is; the strings live through each call.
        unsafe {
            let manager = self.webview.cast::<ICoreWebView2_2>()?.CookieManager()?;
            for cookie in cookies {
                let made = manager.CreateCookie(
                    &HSTRING::from(&cookie.name),
                    &HSTRING::from(&cookie.value),
                    &HSTRING::from(&cookie.domain),
                    &HSTRING::from(&cookie.path),
                )?;
                if !cookie.session {
                    made.SetExpires(cookie.expires)?;
                }
                made.SetIsHttpOnly(cookie.http_only)?;
                made.SetIsSecure(cookie.secure)?;
                made.SetSameSite(COREWEBVIEW2_COOKIE_SAME_SITE_KIND(cookie.same_site))?;
                manager.AddOrUpdateCookie(&made)?;
            }
        }
        Ok(())
    }

    /// The scale the page is drawn at, as a monitor's: its CSS pixels this many of the WebView's, the page's own
    /// pixel ratio (`devicePixelRatio`), its bounds still the WebView's pixels.
    pub fn set_rasterization_scale(&self, scale: f64) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
        // SAFETY: the controller is alive as long as `self`; a plain value.
        unsafe { self.controller.cast::<ICoreWebView2Controller3>()?.SetRasterizationScale(scale) }
    }

    /// A DevTools protocol method called, waiting for its answer (JSON).
    pub fn devtools_answer(&self, method: &str, params: &str) -> Result<String, Error> {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        let webview = self.webview.clone();
        let (method, params) = (HSTRING::from(method), HSTRING::from(params));
        let result = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let written = result.clone();
        CallDevToolsProtocolMethodCompletedHandler::wait_for_async_operation(
            // SAFETY: the strings live through the call; the handler is kept alive until WebView2 calls it.
            Box::new(move |handler| unsafe {
                webview
                    .CallDevToolsProtocolMethod(&method, &params, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, json| {
                *written.borrow_mut() = json;
                error
            }),
        )?;
        Ok(result.take())
    }

    /// The page's picture as WebView2 draws it, written to `path` as a PNG, without waiting: `done` once it's
    /// written (`true`) or failed.
    pub fn capture_png_later(&self, path: &Path, done: impl FnOnce(bool) + 'static) -> Result<(), Error> {
        use webview2_com::CapturePreviewCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        use windows::Win32::System::Com::{STGM_CREATE, STGM_WRITE};
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
        // SAFETY: the path lives through the call; the stream it gives is ours.
        let stream = unsafe {
            SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), (STGM_CREATE | STGM_WRITE).0, 0, true, None)?
        };
        let mut done = Some(done);
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |error| {
            if let Some(done) = done.take() {
                done(error.is_ok());
            }
            Ok(())
        }));
        // SAFETY: the stream is a local for the call (WebView2 keeps its own reference while it writes, letting go
        // as it's done); WebView2 keeps its own reference to the handler.
        unsafe { self.webview.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler)? };
        Ok(())
    }
}

/// A cookie as one profile has it, to give another ([`OffscreenWebView::cookies`], [`OffscreenWebView::add_cookies`]).
#[derive(Clone)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// When it expires, seconds since 1970 (none: `session`, it goes with the browser).
    pub expires: f64,
    pub http_only: bool,
    pub secure: bool,
    pub session: bool,
    /// WebView2's same-site kind (`COREWEBVIEW2_COOKIE_SAME_SITE_KIND`).
    pub same_site: i32,
}

/// The WebView2 browser processes the host started (its WebViews' and sign-in windows'): any other WebView2
/// browser of WestPlay's is the companion window's own.
pub fn host_browsers() -> Vec<u32> {
    BROWSERS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Has the WebViews made from now on draw on the GPU this argument names (`None`: the one Windows lists
/// first).
pub fn draw_on(argument: Option<String>) {
    *GPU_ARGUMENT.lock().unwrap_or_else(|e| e.into_inner()) = argument;
}

/// Waits, up to `timeout`, for the WebView2 browsers this process started to exit, once their WebViews are
/// gone: a browser still running with other arguments refuses a new WebView in its profile.
pub fn wait_for_browsers(timeout: Duration) {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    let started = Instant::now();
    let browsers = std::mem::take(&mut *BROWSERS.lock().unwrap_or_else(|e| e.into_inner()));
    for pid in browsers {
        // SAFETY: a handle to wait on, closed once after.
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { continue };
            let left = timeout.saturating_sub(started.elapsed()).as_millis() as u32;
            if WaitForSingleObject(process, left) == WAIT_TIMEOUT {
                log!("WebView2's browser {pid} hasn't exited");
            }
            let _ = CloseHandle(process);
        }
    }
}

/// A WebView2 process that failed, as far as it matters to WestPlay (the others, such as its GPU process,
/// WebView2 restarts by itself).
/// Ordered by how much they take to recover from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    /// A frame's process exited: the iframe it drew is blank, the page around it is not. A
    /// reload of the page would lose what else it holds (a player's song, its place), so only
    /// the frames named are loaded again (`reload_frames`); the page is only reloaded when
    /// WebView2 names no frame to reload.
    Frame,
    /// The page's own process exited or stopped responding: the page is gone (blank) until reloaded.
    Page,
    /// The browser process exited: the whole WebView is gone and must be created again.
    Browser,
}

/// A frame WebView2 named when its process failed: what to look for in the page (`name`, the
/// `name` attribute, or `source`, the `src`), and what to load again (`source`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct FailedFrame {
    pub name: String,
    pub source: String,
}

/// The frame the thread's WebViews render onto, `width` x `height`: one compositor, and the visual that is
/// captured, holding each WebView's visual.
pub struct Stage {
    _dispatcher: DispatcherQueueController,
    compositor: Compositor,
    /// The frame captured.
    root: ContainerVisual,
    /// What's on the frame (the cabin page, the players), laid out at the page's size and squeezed into the
    /// frame where the page is taller ([`Stage::set_page_height`]).
    page: ContainerVisual,
    /// The cluster page's visual, on the frame's rows below the cabin page's ([`Stage::set_cluster_place`]).
    cluster: ContainerVisual,
    page_size: PageSize,
}

/// The page's size (width, height), as the stage has it now: the players keep their videos within it.
pub type PageSize = Rc<Cell<(u32, u32)>>;

impl Stage {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        // Windows.UI.Composition needs a DispatcherQueue on this thread.
        // SAFETY: the options are complete and describe this thread, which has no queue yet (one `Stage` per thread).
        let dispatcher = unsafe {
            CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?
        };
        let compositor = Compositor::new()?;
        let root = compositor.CreateContainerVisual()?;
        root.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
        let page = compositor.CreateContainerVisual()?;
        page.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
        root.Children()?.InsertAtTop(&page)?;
        // The cluster page's, on the frame's rows below the cabin page's (a stage two pages tall: the cabin's
        // [`westplay_shared::SCREEN_HEIGHT`] rows over the cluster's).
        let cluster = compositor.CreateContainerVisual()?;
        cluster.SetSize(Vector2 { X: width as f32, Y: westplay_shared::SCREEN_HEIGHT as f32 })?;
        cluster.SetOffset(windows_numerics::Vector3 { X: 0.0, Y: westplay_shared::SCREEN_HEIGHT as f32, Z: 0.0 })?;
        cluster.SetIsVisible(false)?;
        root.Children()?.InsertAtTop(&cluster)?;
        Ok(Self {
            _dispatcher: dispatcher,
            compositor,
            root,
            page,
            cluster,
            page_size: Rc::new(Cell::new((width, height))),
        })
    }

    /// The whole frame, for capture.
    pub fn visual(&self) -> windows::core::Result<Visual> {
        self.root.cast()
    }

    /// Puts a WebView's visual on the frame: over the rest, or under it.
    pub fn add(&self, view: &OffscreenWebView, on_top: bool) -> windows::core::Result<()> {
        let children = self.page.Children()?;
        if on_top { children.InsertAtTop(&view.root) } else { children.InsertAtBottom(&view.root) }
    }

    /// Keep the cabin's controls and pointer above a sign-in page, and any players below it.
    pub fn add_below(&self, view: &OffscreenWebView, cabin: &OffscreenWebView) -> windows::core::Result<()> {
        self.page.Children()?.InsertBelow(&view.root, &cabin.root)
    }

    /// Takes a WebView's visual off the frame (before it's dropped).
    pub fn remove(&self, view: &OffscreenWebView) -> windows::core::Result<()> {
        self.page.Children()?.Remove(&view.root)
    }

    /// Puts the cluster page's WebView on the frame's bottom half (the cluster layout's page).
    pub fn add_cluster(&self, view: &OffscreenWebView) -> windows::core::Result<()> {
        self.cluster.Children()?.InsertAtTop(&view.root)
    }

    /// Takes the cluster page's WebView off the frame (before it's dropped).
    pub fn remove_cluster(&self, view: &OffscreenWebView) -> windows::core::Result<()> {
        self.cluster.Children()?.Remove(&view.root)
    }

    /// Lays the cluster page out on the frame's bottom [`westplay_shared::SCREEN_HEIGHT`] rows, `page_height` tall
    /// (`westplay_shared::page_height` of the cluster layout: 480), squeezed into them as the game squeezes a
    /// screen's page into its own rows. Shown or not (the app's setting): [`Stage::show_cluster`].
    pub fn set_cluster_place(&self, page_height: u32) -> windows::core::Result<()> {
        let height = page_height.max(1);
        self.cluster.SetSize(Vector2 { X: self.page_size.get().0 as f32, Y: height as f32 })?;
        self.cluster
            .SetScale(windows_numerics::Vector3 { X: 1.0, Y: westplay_shared::SCREEN_HEIGHT as f32 / height as f32, Z: 1.0 })?;
        self.cluster
            .SetOffset(windows_numerics::Vector3 { X: 0.0, Y: westplay_shared::SCREEN_HEIGHT as f32, Z: 0.0 })?;
        Ok(())
    }

    /// Shows the cluster page on the frame, or leaves the frame's bottom half empty (transparent: the game's own
    /// cluster shows through the mod's transparent texture).
    pub fn show_cluster(&self, shown: bool) -> windows::core::Result<()> {
        self.cluster.SetIsVisible(shown)
    }

    /// The page's size as it changes, for what keeps within it.
    pub fn page_size(&self) -> PageSize {
        self.page_size.clone()
    }

    /// Lays what's on the frame out where `place` has it (`westplay_shared::page_place`): `place.width` wide and
    /// `place.height` tall, on the frame's `place.columns × place.rows` from its `place.left` and `place.top`, squeezed into
    /// them: a screen the game shows the frame on in another shape stretches it back, and a bus's Gps part shows only
    /// its glass's part of the frame. The WebViews on it are sized by their owners.
    pub fn set_page_place(&self, place: westplay_shared::PagePlace) -> windows::core::Result<()> {
        let (width, height) = (place.width.max(1), place.height.max(1));
        self.page.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
        let squeeze = place.rows as f32 / height as f32;
        let stretch = place.columns as f32 / width as f32;
        self.page.SetScale(windows_numerics::Vector3 { X: stretch, Y: squeeze, Z: 1.0 })?;
        self.page.SetOffset(windows_numerics::Vector3 { X: place.left as f32, Y: place.top as f32, Z: 0.0 })?;
        self.page_size.set((width, height));
        Ok(())
    }
}

pub struct OffscreenWebView {
    /// The WebView2 environment it was made in: another WebView on its profile is made from it (a second
    /// environment on a profile in use is refused).
    environment: ICoreWebView2Environment,
    root: ContainerVisual,
    host: HWND,
    composition: ICoreWebView2CompositionController,
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    /// JSON messages the page posted (`chrome.webview.postMessage`), until taken by `take_page_messages`.
    page_messages: Rc<RefCell<Vec<String>>>,
    /// The worst process failure since last taken (`take_failure`).
    failure: Rc<Cell<Option<Failure>>>,
    /// The frames WebView2 named for the last failure of theirs (`take_frames`).
    frames: Rc<RefCell<Vec<FailedFrame>>>,
    /// The rate its page is drawn at, a second (0: as often as the display draws it), whether it is on the stage, and
    /// whether its page has been given the script that holds it to that rate (`set_pace`).
    pace: Rc<Cell<u32>>,
    shown: Rc<Cell<bool>>,
    paced: Rc<Cell<bool>>,
    /// Whether its page keeps its own rate on the stage instead of the screen's (`keep_own_rate`): the cab's page and
    /// the cluster's, whose maps draw a frame only as often as the host's own comes (ui/src/cabin/maps/frameCap.ts).
    own: Rc<Cell<bool>>,
    /// Which of [`PACES`] this one is, for [`set_stage_pace`] to reach it and its going to be taken out.
    pace_id: u32,
    pub version: String,
}

impl OffscreenWebView {
    /// A WebView of `width` x `height` on `stage`'s compositor (not on the frame until [`Stage::add`]).
    pub fn new(stage: &Stage, width: u32, height: u32, user_data: &Path) -> Result<Self, Error> {
        Self::in_environment(stage, width, height, create_environment(user_data, true)?)
    }

    /// A WebView as [`OffscreenWebView::new`], in a WebView2 environment already made: another WebView of a
    /// profile in use ([`OffscreenWebView::environment`]), or one of [`browsing_environment`].
    pub fn in_environment(
        stage: &Stage,
        width: u32,
        height: u32,
        environment: ICoreWebView2Environment,
    ) -> Result<Self, Error> {
        Self::hosted(stage, width, height, environment, false)
    }

    /// A WebView as [`OffscreenWebView::in_environment`], for web pages of anyone's (Safari's): its hidden host
    /// window at the screen's top left, of no size. A page sees the mouse where its window is: off the desktop, at
    /// (-32000, -32000) less the window's own (0, 0), the like of which no browser gives, and bot checks (Cloudflare's)
    /// fail it (owner 2026-11-08). WebView2's window over the host's client area that takes the mouse (below) has
    /// nothing to cover there: the host has no client area; the page's size is its bounds', not the host's.
    pub fn on_screen(
        stage: &Stage,
        width: u32,
        height: u32,
        environment: ICoreWebView2Environment,
    ) -> Result<Self, Error> {
        Self::hosted(stage, width, height, environment, true)
    }

    fn hosted(
        stage: &Stage,
        width: u32,
        height: u32,
        environment: ICoreWebView2Environment,
        on_screen: bool,
    ) -> Result<Self, Error> {
        let root = stage.compositor.CreateContainerVisual()?;
        root.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;

        // WebView2 needs a parent HWND for focus and DPI; it is never shown. Far off the desktop: WebView2 puts a
        // window of its own over the host's client area and shows it, drawing nothing but taking the clicks
        // there; at (0, 0) it covered the top left of the player's main screen, where the desktop's icons are
        // (players' reports, reproduced by the owner 2026-10-21). The page's size and scale don't follow the
        // host's place (`SetRasterizationScale` below, its input sent by WestPlay), and its rendering isn't
        // paused for a window out of sight (`create_environment`: no occlusion).
        // SAFETY: a window of the system's own `STATIC` class, its strings static; no parent or menu.
        let host = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("westplay-offscreen-host"),
                if on_screen { WS_POPUP } else { WS_OVERLAPPEDWINDOW },
                if on_screen { 0 } else { OFF_THE_DESKTOP },
                if on_screen { 0 } else { OFF_THE_DESKTOP },
                if on_screen { 0 } else { width as i32 },
                if on_screen { 0 } else { height as i32 },
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        // The page takes input only from WestPlay (`send_mouse`). Disabled, the window and the WebView's own
        // windows inside it get none of the real mouse: otherwise, once a click makes the WebView capture the
        // mouse, the player's real clicks and the real cursor (wherever the game parked it) reach the page too.
        // SAFETY: `host` was just created on this thread.
        unsafe {
            let _ = EnableWindow(host, false);
        }


        // SAFETY: WebView2 writes a CoTaskMem string into `version`, read before it's dropped.
        let version = unsafe {
            let mut version = PWSTR::null();
            environment.BrowserVersionString(&mut version)?;
            version.to_string()?
        };
        let composition = create_composition_controller(&environment.cast()?, host)?;
        let controller: ICoreWebView2Controller = composition.cast()?;
        // SAFETY: the controller and `root` were made above and are alive; the colour and bounds are plain values.
        unsafe {
            composition.SetRootVisualTarget(&root)?;
            // Render at exactly width x height regardless of the monitor's DPI.
            let controller3: ICoreWebView2Controller3 = controller.cast()?;
            controller3.SetShouldDetectMonitorScaleChanges(false)?;
            controller3.SetRasterizationScale(1.0)?;
            // Transparent: what the page leaves transparent stays transparent in the frames, and the game's own
            // screen shows through there (the truck's OEM strip around CarPlay).
            controller.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                A: 0,
                R: 0,
                G: 0,
                B: 0,
            })?;
            controller.SetBounds(RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 })?;
            controller.SetIsVisible(true)?;
            // A drag inside the page (its sliders, its player) mustn't become one of the desktop's drops: WebView2
            // would then run OLE's own modal loop on this thread, which pumps messages here and only ends with the
            // drag — the input that would end it is sent by this very thread (PL 2026-10-27: QQ Music's volume
            // slider froze the host and blanked the truck's screen). Nothing here takes a drop.
            if let Ok(controller4) = controller.cast::<ICoreWebView2Controller4>() {
                let _ = controller4.SetAllowExternalDrop(false);
            }
        }
        // SAFETY: the controller was just created and isn't closed.
        let webview = unsafe { controller.CoreWebView2()? };
        note_browser(&webview);
        // A car screen, not a browser: no context menu, zooming, link previews in the corner or swipe-to-go-back.
        // SAFETY: the WebView's settings object, alive while the WebView is; plain values only.
        unsafe {
            let settings = webview.Settings()?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.cast::<ICoreWebView2Settings5>()?.SetIsPinchZoomEnabled(false)?;
            settings.cast::<ICoreWebView2Settings6>()?.SetIsSwipeNavigationEnabled(false)?;
        }

        let page_messages = Rc::new(RefCell::new(Vec::new()));        let queue = page_messages.clone();
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_webview, args| {
            if let Some(args) = args {
                let mut message = PWSTR::null();
                // SAFETY: WebView2 writes a CoTaskMem string into `message`, freed by `CoTaskMemPWSTR`.
                if unsafe { args.WebMessageAsJson(&mut message) }.is_ok() {
                    queue.borrow_mut().push(CoTaskMemPWSTR::from(message).to_string());
                }
            }
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to the handler.
        unsafe { webview.add_WebMessageReceived(&handler, &mut token)? };

        let failure = Rc::new(Cell::new(None));
        let frames = Rc::new(RefCell::new(Vec::new()));
        let failed = failure.clone();
        let broken = frames.clone();
        let handler = ProcessFailedEventHandler::create(Box::new(move |_webview, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                // SAFETY: `args` is the event's, alive through the callback; `kind` is a local it writes.
                unsafe { args.ProcessFailedKind(&mut kind)? };
                if let Some(this) = failure_of(kind) {
                    // A browser failure outranks a page failure noted before it.
                    if this == Failure::Frame {
                        broken.borrow_mut().extend(frames_of(&args));
                    } else {
                        broken.borrow_mut().clear();
                    }
                    failed.set(failed.get().max(Some(this)));
                }
            }
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to the handler.
        unsafe { webview.add_ProcessFailed(&handler, &mut token)? };

        let pace = Rc::new(Cell::new(0u32));
        let shown = Rc::new(Cell::new(true));
        let paced = Rc::new(Cell::new(false));
        let own = Rc::new(Cell::new(false));
        let pace_id = NEXT_PACE_ID.with(|next| {
            let id = next.get();
            next.set(id + 1);
            id
        });
        {
            let returned = pace.clone();
            let handing = paced.clone();
            let registry_paced = paced.clone();
            let held = pace.clone();
            let handler = NavigationCompletedEventHandler::create(Box::new(move |webview, _args| {
                if let Some(webview) = webview {
                    let fps = returned.get();
                    if fps != 0 {
                        // A new document of this page: the screen's rate put to it again (its startup script stops
                        // at the ready).
                        handing.set(true);
                        // SAFETY: the WebView is the event's, alive through the callback; the script is a local.
                        unsafe { let _ = webview.ExecuteScript(&HSTRING::from(pace_script(fps)), None); };
                    }
                }
                Ok(())
            }));
            let mut token = 0;
            // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to it.
            unsafe { webview.add_NavigationCompleted(&handler, &mut token)? };
            PACES.with(|paces| {
                paces
                    .borrow_mut()
                    .push((pace_id, held, shown.clone(), registry_paced, own.clone(), webview.clone()))
            });
        }

        let view = Self {
            environment, root, host, composition, controller, webview, page_messages, failure, frames,
            pace, shown, paced, own, pace_id, version,
        };
        Ok(view)
    }

    /// The worst WebView2 process failure since the last call, if any.
    pub fn take_failure(&self) -> Option<Failure> {
        self.failure.take()
    }

    /// The frames WebView2 named for the last frame failure since the last call, if any.
    pub fn take_frames(&self) -> Vec<FailedFrame> {
        std::mem::take(&mut self.frames.borrow_mut())
    }

    /// Loads the named frames again, and nothing else: the page keeps what it holds (a song
    /// playing, its place) while the iframes whose own process died are drawn anew.
    ///
    /// The frame is found by its `name` or its `src` and given that `src` back, which loads it
    /// again; frames inside it are looked into as far as the page allows (a frame of another
    /// origin throws on `contentDocument`, and that is fine: its own frames go with it).
    /// What WebView2 named but no frame of the page matches is left alone rather than the whole
    /// page being reloaded — a frame that is gone from the page has nothing to bring back.
    pub fn reload_frames(&self, failed: &[FailedFrame]) -> windows::core::Result<()> {
        let list = serde_json::to_string(failed).unwrap_or_else(|_| "[]".to_owned());
        // The page's own frames, matched by name or source; the search goes into nested
        // frames, which a same-origin frame allows and another one refuses (try/catch).
        let script = format!(
            r#"(() => {{
  const failed = {list};
  const again = (page) => {{
    for (const frame of page.querySelectorAll('iframe, frame')) {{
      const one = failed.find((each) =>
        (each.name && each.name === frame.name) ||
        (each.source && each.source === frame.src));
      if (one) {{
        const src = one.source || frame.src;
        frame.src = 'about:blank';
        frame.src = src;
      }} else {{
        try {{
          if (frame.contentDocument) again(frame.contentDocument);
        }} catch {{}}
      }}
    }}
  }};
  again(document);
}})()"#
        );
        // SAFETY: the WebView is ours and alive; the script is a plain string, and nothing
        // of WebView2's memory crosses back through the `None` handler.
        unsafe { self.webview.ExecuteScript(&HSTRING::from(script), None) }
    }

    /// Logs what happens to this WebView's page as `name`'s (`[spotify] …`): each page load, done or failed
    /// with the browser's reason (a name not found, a connection cut: what a DNS or a VPN in the way shows),
    /// and its processes failing (owner 2026-10-21: a player's YouTube never opened, and the log said
    /// nothing). Of the page's address, only its host.
    pub fn log_as(&self, name: &'static str) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS;
        use webview2_com::NavigationCompletedEventHandler;
        use windows::core::BOOL;
        let loaded = NavigationCompletedEventHandler::create(Box::new(move |webview, args| {
            let (Some(webview), Some(args)) = (webview, args) else { return Ok(()) };
            let mut source = PWSTR::null();
            let mut success = BOOL::default();
            // SAFETY: `webview` and `args` are the event's, alive through the callback; WebView2 writes a
            // CoTaskMem string into `source`, freed by `CoTaskMemPWSTR` as it goes.
            let address = unsafe {
                webview.Source(&mut source)?;
                args.IsSuccess(&mut success)?;
                CoTaskMemPWSTR::from(source).to_string()
            };
            let host = host_of(&address);
            if success.as_bool() {
                // A provider callback can carry a one-time login code in the address.
                log!("[{name}] page loaded ({host})");
            } else {
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                // SAFETY: as above; `status` is a local it writes.
                unsafe { args.WebErrorStatus(&mut status)? };
                log!("[{name}] page didn't load ({host}): {}", web_error(status));
            }
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to the
        // handler.
        unsafe { self.webview.add_NavigationCompleted(&loaded, &mut token)? };
        let failed = ProcessFailedEventHandler::create(Box::new(move |_webview, args| {
            if let Some(args) = args {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                // SAFETY: `args` is the event's, alive through the callback; `kind` is a local it writes.
                unsafe { args.ProcessFailedKind(&mut kind)? };
                log!("[{name}] browser process failed: {}", process_failure(kind));
            }
            Ok(())
        }));
        // SAFETY: as above.
        unsafe { self.webview.add_ProcessFailed(&failed, &mut token) }
    }

    /// Calls `changed` with the page's own `<title>` whenever it changes (WebView2's `DocumentTitleChanged`):
    /// no script of WestPlay's in the page, and nothing of its content.
    pub fn watch_title(&self, changed: impl Fn(String) + 'static) -> windows::core::Result<()> {
        let handler = DocumentTitleChangedEventHandler::create(Box::new(move |webview, _args| {
            let Some(webview) = webview else { return Ok(()) };
            let mut title = PWSTR::null();
            // SAFETY: `webview` is the event's, alive through the callback; WebView2 writes a CoTaskMem string
            // into `title`, freed by `CoTaskMemPWSTR`.
            let title = unsafe {
                webview.DocumentTitle(&mut title)?;
                CoTaskMemPWSTR::from(title).to_string()
            };
            changed(title);
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to the
        // handler.
        unsafe { self.webview.add_DocumentTitleChanged(&handler, &mut token) }
    }

    /// Opens the page's new windows (a link with `target="_blank"`, a sign-in popup) in the WebView itself: a
    /// window of the page's own would have nowhere to show.
    pub fn new_windows_here(&self) -> windows::core::Result<()> {
        let handler = NewWindowRequestedEventHandler::create(Box::new(|webview, args| {
            let (Some(webview), Some(args)) = (webview, args) else { return Ok(()) };
            let mut uri = PWSTR::null();
            // SAFETY: `args` is the event's, alive through the callback; WebView2 writes a CoTaskMem string into
            // `uri`, freed by `CoTaskMemPWSTR`.
            let uri = unsafe {
                args.Uri(&mut uri)?;
                args.SetHandled(true)?;
                CoTaskMemPWSTR::from(uri).to_string()
            };
            // That address (no page of its own: this one, at it). Anything else (a `javascript:` link, a file)
            // is dropped.
            crate::log!("webapp: new window asked for: {}", host_of(&uri));
            if uri.starts_with("https://") || uri.starts_with("http://") {
                // SAFETY: the WebView is the event's, alive through the callback; the address lives through the
                // call.
                unsafe { webview.Navigate(&HSTRING::from(uri))? };
            }
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to it.
        unsafe { self.webview.add_NewWindowRequested(&handler, &mut token) }
    }

    /// Logs each address the page goes to: what a site's own page does with a click (no way to see it from
    /// outside otherwise, a click that seems to do nothing being either no navigation at all or one that
    /// went somewhere else).
    pub fn watch_navigation(&self) -> windows::core::Result<()> {
        let handler = NavigationStartingEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            // SAFETY: `args` is the event's, alive through the callback; WebView2 writes a CoTaskMem string
            // into `uri`, freed by `CoTaskMemPWSTR`.
            let uri = unsafe {
                args.Uri(&mut uri)?;
                CoTaskMemPWSTR::from(uri).to_string()
            };
            crate::log!("webapp: page going to: {}", host_of(&uri));
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: the handler and the token are locals for the call; WebView2 keeps its own reference to it.
        unsafe { self.webview.add_NavigationStarting(&handler, &mut token) }
    }

    /// The browser the page takes this for: `agent` as its User-Agent (WebView2's own says "Edg", which some
    /// sites serve a lesser page for).
    pub fn set_user_agent(&self, agent: &str) -> windows::core::Result<()> {
        // SAFETY: the WebView and its settings are alive as long as `self`; the string lives through the call.
        unsafe { self.webview.Settings()?.cast::<ICoreWebView2Settings2>()?.SetUserAgent(&HSTRING::from(agent)) }
    }

    /// The page's previous address in its history.
    pub fn back(&self) -> windows::core::Result<()> {
        // SAFETY: the WebView is alive as long as `self`.
        unsafe { self.webview.GoBack() }
    }

    /// Whether the page has a previous address in its history.
    pub fn can_go_back(&self) -> bool {
        let mut can = windows::core::BOOL::default();
        // SAFETY: a plain value the call writes.
        unsafe { self.webview.CanGoBack(&mut can) }.is_ok() && can.as_bool()
    }

    /// Gives the page the keyboard's focus (the player clicked on it).
    pub fn focus(&self) -> windows::core::Result<()> {
        // SAFETY: the controller is alive as long as `self`; the reason is a plain value.
        unsafe { self.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) }
    }

    /// The page's pixels against the frame's: below 1.0 the page lays out larger than the view it shows in
    /// (more of it visible, its words smaller), which is how a page laid out for a desktop is shown whole.
    pub fn set_zoom(&self, factor: f64) -> windows::core::Result<()> {
        // SAFETY: the controller is alive as long as `self`; a plain value.
        unsafe { self.controller.SetZoomFactor(factor) }
    }

    /// Loads the page again (after its process failed).
    pub fn reload(&self) -> windows::core::Result<()> {
        // SAFETY: the WebView is alive as long as `self`.
        unsafe { self.webview.Reload() }
    }

    /// Runs a DevTools protocol method in this page, without waiting for its answer
    /// (`ICoreWebView2::CallDevToolsProtocolMethod`; nothing is read back).
    ///
    /// The cabin's own input method commits what the player picked through it (`Input.insertText`): that is the
    /// browser's **own input pipeline**, which is the only way into a field a page keeps to itself — Bilibili's
    /// own components, a field React draws again — and it is what a real input method's commit is (2026-10-31).
    pub fn devtools(&self, method: &str, parameters: &str) -> windows::core::Result<()> {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_error, _json| Ok(())));
        // SAFETY: the strings are locals for the call; WebView2 keeps its own reference to the handler.
        unsafe {
            self.webview.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(parameters), &handler)
        }
    }

    /// Where on the stage the WebView shows, and its size: the page lays itself out at that size.
    pub fn place(&self, x: f32, y: f32, width: u32, height: u32) -> windows::core::Result<()> {
        self.root.SetOffset(windows_numerics::Vector3 { X: x, Y: y, Z: 0.0 })?;
        self.root.SetScale(windows_numerics::Vector3 { X: 1.0, Y: 1.0, Z: 1.0 })?;
        self.root.SetSize(Vector2 { X: width as f32, Y: height as f32 })?;
        // SAFETY: the controller is alive as long as `self`; the bounds are plain values.
        unsafe { self.controller.SetBounds(RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }) }
    }

    /// The page laid out large, in the shape of the rectangle `x, y, width, height` of the stage and as big
    /// as fits in `room` (width, height), its picture shrunk evenly into the rectangle: a small view of a
    /// page that stays large (a video there keeps its quality, and its shape: it's contained in the page).
    pub fn fit(&self, room: (u32, u32), x: f32, y: f32, width: u32, height: u32) -> windows::core::Result<()> {
        let (page_width, page_height, scale) = fitted(room, width, height);
        self.place(x, y, page_width, page_height)?;
        self.root.SetScale(windows_numerics::Vector3 { X: scale, Y: scale, Z: 1.0 })
    }

    /// Its WebView2 environment, for another WebView on its profile (a window: signin.rs).
    pub fn environment(&self) -> &ICoreWebView2Environment {
        &self.environment
    }

    /// Forgets every cookie of the WebView's profile (signing out of whatever it was signed in to), coming back
    /// once they're gone: a page loaded after this is signed out. (Deleting them through the cookie manager only
    /// starts it: a page loaded straight after could still find the sign-in, and say so.) Cookies only: the
    /// cabin page shares a profile with YouTube's, and keeps its settings in its own storage.
    pub fn delete_cookies(&self) -> windows::core::Result<()> {
        use webview2_com::ClearBrowsingDataCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES, ICoreWebView2_13, ICoreWebView2Profile2,
        };
        // SAFETY: the WebView is alive as long as `self`, and so is the profile it gives.
        let profile: ICoreWebView2Profile2 = unsafe { self.webview.cast::<ICoreWebView2_13>()?.Profile()? }.cast()?;
        let cleared = ClearBrowsingDataCompletedHandler::wait_for_async_operation(
            // SAFETY: the profile lives in the closure through the call; the handler is kept alive until WebView2
            // calls it.
            Box::new(move |handler| unsafe {
                profile
                    .ClearBrowsingData(COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(|error| error),
        );
        if cleared.is_ok() {
            return Ok(());
        }
        // Not waited for, then: the cookie manager's way, at least started.
        // SAFETY: the WebView is alive as long as `self`, and so is the cookie manager it gives.
        unsafe { self.webview.cast::<ICoreWebView2_2>()?.CookieManager()?.DeleteAllCookies() }
    }

    /// Sets the cookie `name` (`value`) on `domain` for a year, secure, as a site's own page would: unless the
    /// profile has it for `url` already with a value `kept` keeps (a choice made there before). Comes back once
    /// it's set, for a page loaded after it to have it.
    pub fn set_cookie_unless(
        &self,
        url: &str,
        domain: &str,
        name: &str,
        value: &str,
        kept: impl Fn(&str) -> bool,
    ) -> Result<(), Error> {
        use webview2_com::GetCookiesCompletedHandler;
        // SAFETY: the WebView is alive as long as `self`, and so is the cookie manager it gives.
        let manager = unsafe { self.webview.cast::<ICoreWebView2_2>()?.CookieManager()? };
        let asked = manager.clone();
        let uri = HSTRING::from(url);
        let wanted = name.to_owned();
        let found: Rc<RefCell<Option<String>>> = Rc::default();
        let seen = found.clone();
        GetCookiesCompletedHandler::wait_for_async_operation(
            // SAFETY: `uri` lives through the call; the handler is kept alive until WebView2 calls it.
            Box::new(move |handler| unsafe {
                asked.GetCookies(&uri, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, list| {
                error?;
                let Some(list) = list else { return Ok(()) };
                let mut count = 0;
                // SAFETY: the list is WebView2's, alive through this call; each string it hands over is ours to
                // free, which `take_pwstr` does.
                unsafe {
                    list.Count(&mut count)?;
                    for index in 0..count {
                        let cookie = list.GetValueAtIndex(index)?;
                        let mut named = PWSTR::null();
                        cookie.Name(&mut named)?;
                        if webview2_com::take_pwstr(named) == wanted {
                            let mut set = PWSTR::null();
                            cookie.Value(&mut set)?;
                            *seen.borrow_mut() = Some(webview2_com::take_pwstr(set));
                        }
                    }
                }
                Ok(())
            }),
        )?;
        if found.borrow().as_deref().is_some_and(kept) {
            return Ok(());
        }
        let year = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|now| now.as_secs_f64() + 365.0 * 86_400.0)
            .unwrap_or(-1.0);
        // SAFETY: the cookie manager is alive (above); the strings are locals for the calls.
        unsafe {
            let cookie =
                manager.CreateCookie(&HSTRING::from(name), &HSTRING::from(value), &HSTRING::from(domain), w!("/"))?;
            cookie.SetIsSecure(true)?;
            cookie.SetExpires(year)?;
            manager.AddOrUpdateCookie(&cookie)?;
        }
        Ok(())
    }

    /// Whether the WebView shows on the stage (hidden, its page runs on: a video still plays its sound).
    ///
    /// **Only the visual**: a hidden page keeps drawing (`set_drawn` is *not* called here). 3.0.3+5 held every
    /// hidden page's WebView too, and QQ Music's page — hidden from its start, since the cab page draws its
    /// player — went silent (`[qq music] no stream (result 104003)`, then the CDN refusing every fresh `vkey`).
    /// Whether the hold caused it or the account's session did can't be told apart from one machine, so the hold
    /// is the caller's (`OffscreenWebView::set_drawn`) and only pages that are neither on the stage nor playing
    /// anything take it (the cluster page, `lib.rs`).
    pub fn show(&self, shown: bool) -> windows::core::Result<()> {
        self.root.SetIsVisible(shown)?;
        self.shown.set(shown);
        // On the stage: the screen's own rate (Settings › Screen Refresh Rate), unless it keeps its own (the cab's
        // page and the cluster's). Off it: a handful of frames a second, its sound as it was (owner 2026-12-08).
        self.set_pace(if !shown {
            HIDDEN_PACE
        } else if self.own.get() {
            0
        } else {
            stage_pace()
        });
        Ok(())
    }

    /// Lets its page keep its own rate while it is on the stage, instead of the screen's (Settings › Screen Refresh
    /// Rate): the cab's page and the cluster's, whose maps must draw more often than the host sends frames for a
    /// hand-over to find a new one each time (ui/src/cabin/maps/frameCap.ts, owner 2026-12-08: at 60 the map's zoom
    /// stepped). Still a handful of frames a second while it is off the stage.
    pub fn keep_own_rate(&self) {
        self.own.set(true);
        if self.shown.get() && self.pace.get() != 0 {
            self.set_pace(0);
        }
    }

    /// Holds the page's own frames to `fps` a second (0: as often as the display draws it): its `requestAnimationFrame`
    /// callbacks run together that often, and its CSS animations stand still while it is slow. Nothing of its sound is
    /// touched: its page keeps running, as when it's merely off the stage.
    pub fn set_pace(&self, fps: u32) {
        if self.pace.get() == fps && self.paced.get() {
            return;
        }
        self.pace.set(fps);
        // Kept in the log: a page's rate is what the owner checks when a screen looks heavy or a player's picture
        // jerks (app.log, `pac`).
        crate::log!("pac {}: {} fps, {}", self.pace_id, fps, if self.shown.get() { "on the stage" } else { "off it" });
        if !self.paced.replace(true) {
            // Before the page's own scripts, at every document of it: a page that keeps its own `requestAnimationFrame`
            // reference (a player's loop) is still paced, and one that loads again keeps its rate.
            if let Err(error) = self.add_startup_script(PACE_INSTALL) {
                crate::log!("webview: its page couldn't be paced: {error}");
            }
        }
        if let Err(error) = self.execute_script(&pace_script(fps)) {
            crate::log!("webview: its page's rate couldn't be put to it: {error}");
        }
    }

    /// Lets the page draw, or holds it: held, WebView2 makes no frames of it at all, and the page is told it's
    /// out of sight (its `requestAnimationFrame` loop stops, its timers slow). For a page that has to keep running
    /// unseen — a video whose sound the player listens to, a player left on while the maps show — see
    /// [`OffscreenWebView::show`]: it is not held, and its sound carries on as it did.
    pub fn set_drawn(&self, drawn: bool) -> windows::core::Result<()> {
        // SAFETY: the controller was made with this WebView and lives as long as it; a plain value.
        unsafe { self.controller.SetIsVisible(drawn) }
    }

    /// Mutes the WebView's sound where it leaves for the PC's speakers (its page still makes it: what the
    /// page measures of it is as it was).
    pub fn set_muted(&self, muted: bool) -> windows::core::Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
        // SAFETY: the WebView is alive as long as `self`; a plain value.
        unsafe { self.webview.cast::<ICoreWebView2_8>()?.SetIsMuted(muted) }
    }

    /// Runs `script` in every page the WebView loads, before the page's own scripts.
    pub fn add_startup_script(&self, script: &str) -> Result<(), Error> {
        let webview = self.webview.clone();
        let script = HSTRING::from(script);
        AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
            // SAFETY: `script` lives through the call; the handler is kept alive until WebView2 calls it.
            Box::new(move |handler| unsafe {
                webview
                    .AddScriptToExecuteOnDocumentCreated(&script, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(|error, _id| error),
        )?;
        Ok(())
    }

    /// Tests: the page's picture, as WebView2 draws it, written to `path` as a PNG (to see what a page shows).
    #[cfg(test)]
    pub fn capture_png(&self, path: &Path) -> Result<(), Error> {
        use webview2_com::CapturePreviewCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
        use windows::Win32::System::Com::{STGM_CREATE, STGM_WRITE};
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
        // SAFETY: the path lives through the call; the stream it gives is ours.
        let stream = unsafe {
            SHCreateStreamOnFileEx(&HSTRING::from(path.as_os_str()), (STGM_CREATE | STGM_WRITE).0, 0, true, None)?
        };
        let webview = self.webview.clone();
        CapturePreviewCompletedHandler::wait_for_async_operation(
            // SAFETY: the stream lives in the closure through the call; the handler is kept alive until WebView2
            // calls it.
            Box::new(move |handler| unsafe {
                webview
                    .CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(|error| error),
        )?;
        Ok(())
    }

    /// Runs `script` in the page, without waiting: `done` gets its result as JSON once WebView2 has it (nothing
    /// if the script couldn't run).
    pub fn run_script(&self, script: &str, done: impl FnOnce(String) + 'static) -> windows::core::Result<()> {
        use webview2_com::ExecuteScriptCompletedHandler;
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |error, json| {
            if error.is_ok() {
                done(json);
            }
            Ok(())
        }));
        // SAFETY: the script is a local for the call; WebView2 keeps its own reference to the handler.
        unsafe { self.webview.ExecuteScript(&HSTRING::from(script), &handler) }
    }

    /// Tests: runs `script` in the page, and its result as JSON (to measure what a page lays out).
    #[cfg(test)]
    pub fn evaluate(&self, script: &str) -> Result<String, Error> {
        use webview2_com::ExecuteScriptCompletedHandler;
        let webview = self.webview.clone();
        let script = HSTRING::from(script);
        let result = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let written = result.clone();
        ExecuteScriptCompletedHandler::wait_for_async_operation(
            // SAFETY: `script` lives through the call; the handler is kept alive until WebView2 calls it.
            Box::new(move |handler| unsafe {
                webview.ExecuteScript(&script, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |error, json| {
                *written.borrow_mut() = json;
                error
            }),
        )?;
        Ok(result.take())
    }

    /// Serves `folder` at `https://{host_name}/`, to the page served from it.
    pub fn map_folder(&self, host_name: &str, folder: &Path) -> windows::core::Result<()> {
        self.serve(host_name, folder, false)
    }

    /// Serves nothing more at `https://{host_name}/` (a folder mapped there before: Player's music folder, as the
    /// game played changes).
    pub fn unmap_folder(&self, host_name: &str) {
        // SAFETY: the WebView is alive as long as `self`; the name lives through the call.
        unsafe {
            if let Ok(view) = self.webview.cast::<ICoreWebView2_3>() {
                let _ = view.ClearVirtualHostNameToFolderMapping(&HSTRING::from(host_name));
            }
        }
    }

    /// Serves `folder` at `https://{host_name}/` to any page of the WebView's, fetched across origins too
    /// (the map's tiles, fetched by MapLibre's worker from the cabin page).
    pub fn map_folder_to_any_page(&self, host_name: &str, folder: &Path) -> windows::core::Result<()> {
        self.serve(host_name, folder, true)
    }

    fn serve(&self, host_name: &str, folder: &Path, any_page: bool) -> windows::core::Result<()> {
        // WebView2 serves nothing from a folder named in Windows' long form (`\\?\C:\…`, as an installed
        // WestPlay's own folder comes): every file fails with ERR_INVALID_URL. Named plainly, it does.
        let folder = westplay_setup::places::plain(folder);
        let access = if any_page {
            COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW
        } else {
            COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS
        };
        // SAFETY: the WebView is alive as long as `self`; the strings live through the call.
        unsafe {
            self.webview.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
                &HSTRING::from(host_name),
                &HSTRING::from(folder.as_os_str()),
                access,
            )
        }
    }

    pub fn navigate(&self, url: &str) -> windows::core::Result<()> {
        // SAFETY: the WebView is alive as long as `self`; the address lives through the call.
        unsafe { self.webview.Navigate(&HSTRING::from(url)) }
    }

    pub fn navigate_to_string(&self, html: &str) -> windows::core::Result<()> {
        // SAFETY: the WebView is alive as long as `self`; the page lives through the call.
        unsafe { self.webview.NavigateToString(&HSTRING::from(html)) }
    }

    /// Messages the page posted since the last call, oldest first.
    pub fn take_page_messages(&self) -> Vec<String> {
        std::mem::take(&mut self.page_messages.borrow_mut())
    }

    pub fn post_json(&self, json: &str) -> windows::core::Result<()> {
        // SAFETY: the WebView is alive as long as `self`; the message lives through the call.
        unsafe { self.webview.PostWebMessageAsJson(&HSTRING::from(json)) }
    }

    /// Runs `script` in the page, now.
    ///
    /// How a page that is a whole site of the site's own is reached: the site's own scripts bring
    /// their own `chrome.webview` handlers, and a message posted to that event was never seen
    /// (see `qq_music.rs`'s `post_script`, `bilibili.rs`'s `pass_script`).
    pub fn execute_script(&self, script: &str) -> windows::core::Result<()> {
        // No handler: whether the script ran is the page's own business, and a command it couldn't
        // run is one it had nothing to do with.
        // SAFETY: the WebView is alive as long as `self`; the script lives through the call.
        unsafe { self.webview.ExecuteScript(&HSTRING::from(script), None) }
    }

    /// Mouse input for the page, at `point` in page pixels (`data`: wheel delta, or which X button).
    pub fn send_mouse(
        &self,
        kind: COREWEBVIEW2_MOUSE_EVENT_KIND,
        keys: COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
        data: u32,
        point: POINT,
    ) -> windows::core::Result<()> {
        // SAFETY: the composition controller is alive as long as `self`; plain values only.
        unsafe { self.composition.SendMouseInput(kind, keys, data, point) }
    }
}

impl Drop for OffscreenWebView {
    fn drop(&mut self) {
        PACES.with(|paces| paces.borrow_mut().retain(|entry| entry.0 != self.pace_id));
        // SAFETY: the controller is closed once, on the thread that made it, before its window goes.
        unsafe {
            let _ = self.controller.Close();
            let _ = DestroyWindow(self.host);
        }
    }
}

/// The page for [`OffscreenWebView::fit`]: `width` x `height` grown evenly until it fills `room` one way,
/// and how much to shrink it by to be `width` x `height` again.
fn fitted((room_width, room_height): (u32, u32), width: u32, height: u32) -> (u32, u32, f32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let grow = (room_width as f32 / width).min(room_height as f32 / height).max(1.0);
    ((width * grow).round() as u32, (height * grow).round() as u32, 1.0 / grow)
}

/// The frames WebView2 names for a process that just failed: what `reload_frames` looks for.
///
/// Its second interface (the one the event's arguments are queried for here) is where the
/// frame list lives; the first has only the kind. Empty when WebView2 names none (a page
/// without iframes, or a version that doesn't say).
fn frames_of(args: &ICoreWebView2ProcessFailedEventArgs) -> Vec<FailedFrame> {
    let Ok(args2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() else {
        return Vec::new();
    };
    // SAFETY: `args` is alive through the callback; the collection and each frame info in it
    // are its own, and `CoTaskMemPWSTR` frees the strings WebView2 hands over.
    unsafe {
        let Ok(collection) = args2.FrameInfosForFailedProcess() else {
            return Vec::new();
        };
        let Ok(infos) = collection.GetIterator() else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        let mut has = windows::core::BOOL::default();
        if infos.HasCurrent(&mut has).is_err() || !has.as_bool() {
            return frames;
        }
        loop {
            let Ok(info) = infos.GetCurrent() else { break };
            let (mut name, mut source) = (PWSTR::null(), PWSTR::null());
            let _ = info.Name(&mut name);
            let _ = info.Source(&mut source);
            let read = |text: PWSTR| {
                if text.is_null() {
                    String::new()
                } else {
                    CoTaskMemPWSTR::from(text).to_string()
                }
            };
            let (name, source) = (read(name), read(source));
            if !name.is_empty() || !source.is_empty() {
                frames.push(FailedFrame { name, source });
            }
            let mut next = windows::core::BOOL::default();
            if infos.MoveNext(&mut next).is_err() || !next.as_bool() {
                break;
            }
        }
        frames
    }
}

/// What a WebView2 process failure means for WestPlay (Microsoft's guidance: reload after the page's
/// process exits or hangs, create the WebView again after the browser process exits; WebView2 restarts its
/// other processes itself, and a frame's process is no concern of a page without frames).
fn failure_of(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> Option<Failure> {
    match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => Some(Failure::Browser),
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => Some(Failure::Page),
        // A frame's own process: only that iframe is blank, the page around it keeps what it
        // holds (owner 2026-11-24, 3.0's own recovery: a player's song went on playing while
        // the video beside it was loaded again).
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => Some(Failure::Frame),
        // The GPU's: WebView2 restarts it, and nothing of the page is lost.
        _ => None,
    }
}

/// A page's address as the log gives it: only its host (`https://www.youtube.com/watch?v=…` → `www.youtube.com`).
pub(crate) fn host_of(address: &str) -> &str {
    let Some((_, rest)) = address.split_once("://") else {
        return if address == "about:blank" { address } else { "" };
    };
    rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("")
}

/// Why a page didn't load, as WebView2 says it.
pub(crate) fn web_error(
    status: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS,
) -> String {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    let name = match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => "host name not resolved",
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT => "can't connect",
        COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE => "server unreachable",
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => "timed out",
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED => "connection aborted",
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET => "connection reset",
        COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => "disconnected",
        COREWEBVIEW2_WEB_ERROR_STATUS_ERROR_HTTP_INVALID_SERVER_RESPONSE => "invalid server response",
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
        | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS => "certificate refused",
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED => "cancelled",
        COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED => "redirect failed",
        COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED => "proxy sign-in required",
        _ => return format!("error {}", status.0),
    };
    name.to_owned()
}

/// Which of a WebView's processes failed, as WebView2 says it.
fn process_failure(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> String {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    let name = match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => "the browser exited",
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => "the page's process exited",
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => "the page stopped responding",
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => "a frame's process exited",
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => "the GPU process exited",
        _ => return format!("kind {}", kind.0),
    };
    name.to_owned()
}

/// A WebView2 environment on the profile at `user_data`: the same one a page of that profile runs on (a
/// sign-in window shares the app's cookies: weblogin.rs).
pub fn environment_for(user_data: &Path) -> Result<ICoreWebView2Environment, Error> {
    create_environment(user_data, true)
}

/// A WebView2 environment on the profile `user_data` for browsing the web (Safari): as the players' own, but a
/// page plays sound by itself only as a browser lets it (once the player has clicked in it), not as it loads.
pub fn browsing_environment(user_data: &Path) -> Result<ICoreWebView2Environment, Error> {
    create_environment(user_data, false)
}

/// Whether `error` is WebView2's "invalid state" (`HRESULT_FROM_WIN32(ERROR_INVALID_STATE)`): a browser of the same
/// profile still running with other options, which starting again can't change. Microsoft's sample app starts WebView2
/// again after any other failure.
pub fn invalid_state(error: &Error) -> bool {
    const INVALID_STATE: windows::core::HRESULT = windows::core::HRESULT(0x8007_139F_u32 as i32);
    let code = match error.downcast_ref::<webview2_com::Error>() {
        Some(webview2_com::Error::WindowsError(error)) => Some(error.code()),
        _ => error.downcast_ref::<windows::core::Error>().map(windows::core::Error::code),
    };
    code == Some(INVALID_STATE)
}

/// `autoplay`: pages play sound without being clicked first (WestPlay's own players, which play as the cab asks).
fn create_environment(user_data: &Path, autoplay: bool) -> Result<ICoreWebView2Environment, Error> {
    let options = CoreWebView2EnvironmentOptions::default();
    // Chromium throttles or stops rendering for hidden or occluded windows; ours is never shown.
    //
    // 2026-11-30：一位玩家的车机白板在 B 站视频开播约 20 秒后冻住，宿主日志连续 45 秒
    // `0 frames a second sent (0 captured …)`，而页面自己仍画 165 帧、视频进度 1:1 在走。抓帧走的是
    // `CreateFromVisual`（capture.rs），Chromium 一旦把视频提升成 DComp 叠加层，这个视觉就不再产出新帧，
    // 抓取回调一次都不来。
    //
    // 3.0.3+2 先把它写进 `--disable-features=…,DirectCompositionVideoOverlays`，玩家跑完仍是
    // `0 captured, 0 woke`：Chromium 没有这个 feature，写了等于没写。3.0.3+3 换成真开关
    // `--disable-direct-composition-video-overlays`，同一个玩家跑完还是 `0 captured, 0 woke`，视频开播前
    // 也只有 7 帧/秒（页面 159）。
    //
    // 2026-11-30 晚：那台机器是 RTX 4080 + AMD 核显（9800X3D）的双显卡，显示器接在 4080 上。Chromium 的
    // GPU 进程默认跟着系统“节能”偏好走，落在核显上，于是这一页每一帧都得从核显拷到 4080 上合成：平时就只有
    // 7 帧/秒，视频一进来（1080p 大纹理）这件拷贝直接垮掉，抓帧一次都不回调。开发机只有一块显卡，复现不了。
    // 当时加过 `--force-high-performance-gpu`（gpu_switches.cc）让 Chromium 自己按高性能挑显卡。
    // 2026-12-03 撤掉：它让 WestPlay 常驻游戏那块独显，和游戏抢显卡，游戏反而掉帧（作者实测）。现在
    // Chromium 按系统默认挑，谁都不抢；要用哪块由玩家在设置里选（graphics.rs），没选就不指定。
    let mut arguments = "--disable-features=CalculateNativeWinOcclusion \
                         --disable-direct-composition-video-overlays \
                         --disable-background-timer-throttling \
                         --disable-renderer-backgrounding --disable-backgrounding-occluded-windows"
        .to_string();
    if autoplay {
        arguments.push_str(" --autoplay-policy=no-user-gesture-required");
    } else {
        // Safari sets the scale of its offscreen tabs to the cab's zoom. Applying the
        // monitor's DPI as well reports a 1040 px tab as 1560 px at 150% and shifts clicks.
        arguments.push_str(" --force-device-scale-factor=1");
    }
    // The GPU it draws on (graphics.rs).
    if let Some(gpu) = GPU_ARGUMENT.lock().unwrap_or_else(|e| e.into_inner()).as_deref() {
        arguments = format!("{arguments} {gpu}");
    }
    // 诊断用：`WESTPLAY_DEBUG_PORT=9222` 时车机页开远程调试，可以用 CDP 量页面实际布局。
    // 不设这个环境变量就完全不开，发布版不受影响。
    //
    // 每个 profile 一个端口：WebView2 的调试端口是按浏览器进程占的，同一端口给两个 profile
    // 建环境时只有先起的那个能监听，其余的连不上（B 站与车机页各在一个 profile 上）。
    // `WESTPLAY_DEBUG_PORT_<名字>` 覆盖某个页面的端口，名字取 profile 目录的最后一段。
    if let Ok(port) = std::env::var("WESTPLAY_DEBUG_PORT") {
        if !port.is_empty() {
            let name = user_data
                .file_name()
                .and_then(|it| it.to_str())
                .unwrap_or("")
                .to_uppercase()
                .replace('-', "_");
            let port = std::env::var(format!("WESTPLAY_DEBUG_PORT_{name}")).unwrap_or(port);
            arguments = format!("{arguments} --remote-allow-origins=* --remote-debugging-port={port}");
            log!("[debug] the pages' remote debugging is on, port {port} ({name})");
        }
    }
    // 2026-11-27：B 站的视频有声音、没有画面（番剧、普通视频都一样）。页面的字都在，只有视频那块黑：
    // 视频被 Chromium 提升成独立的视频叠加层，由 DWM 单独合成，Windows.Graphics.Capture 抓的这个视觉
    // （capture.rs `CreateFromVisual`）里没有那一层。让 B 站的视频在 CPU 上解码，它的帧就落在这一页自己的
    // 表面里，抓得到（owner 2026-11-27: 番剧没画面 / 所有视频没画面）。
    //
    // 只停视频解码，不停整页的 GPU 合成：2026-11-28 一位玩家的车机屏幕冻在最后一帧，日志里页面自己每秒画
    // 165 帧、抓到的却是 0 帧（`0 frames a second sent (0 captured, 0 waited for the game)`，连着 8 分钟），
    // 而不抓帧的那一刻正是 `[bilibili] page loaded`。整页软件合成会把这块窗口从 GPU 的合成里拉出来，
    // Windows 的抓取于是拿不到新帧：视频这一页和车机页在同一块合成面里，两边一起停。
    if user_data
        .file_name()
        .and_then(|it| it.to_str())
        .is_some_and(|name| name.contains("bilibili"))
    {
        arguments.push_str(" --disable-accelerated-video-decode");
    }
    // SAFETY: the options object is ours and alive; the arguments are a plain string.
    unsafe {
        options.set_additional_browser_arguments(arguments);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let user_data = HSTRING::from(user_data.as_os_str());

    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        // SAFETY: the profile folder and the options live through the call; the handler is kept alive until WebView2
        // calls it.
        Box::new(move |handler| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &user_data, &options, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, environment| {
            error?;
            tx.send(environment.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("send environment");
            Ok(())
        }),
    )?;
    Ok(rx.recv()??)
}

fn create_composition_controller(
    environment: &ICoreWebView2Environment3,
    host: HWND,
) -> Result<ICoreWebView2CompositionController, Error> {
    let environment = environment.clone();
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
        // SAFETY: `host` is the WebView's live window; the handler is kept alive until WebView2 calls it.
        Box::new(move |handler| unsafe {
            environment
                .CreateCoreWebView2CompositionController(host, &handler)
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |error, controller| {
            error?;
            tx.send(controller.ok_or_else(|| windows::core::Error::from(E_POINTER))).expect("send controller");
            Ok(())
        }),
    )?;
    Ok(rx.recv()??)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_invalid_state_is_a_failure_starting_again_cant_help() {
        let code = |hresult: u32| windows::core::Error::from(windows::core::HRESULT(hresult as i32));
        let invalid: Error = Box::new(webview2_com::Error::WindowsError(code(0x8007_139F)));
        assert!(invalid_state(&invalid));
        let invalid: Error = Box::new(code(0x8007_139F));
        assert!(invalid_state(&invalid));
        // A player's, 2026-11-11: "the timeout period expired".
        let timed_out: Error = Box::new(webview2_com::Error::WindowsError(code(0x8007_05B4)));
        assert!(!invalid_state(&timed_out));
        assert!(!invalid_state(&Error::from("something else")));
    }

    #[test]
    fn logs_only_a_pages_host() {
        assert_eq!(host_of("https://www.youtube.com/watch?v=abc&t=1"), "www.youtube.com");
        assert_eq!(host_of("https://open.spotify.com"), "open.spotify.com");
        assert_eq!(host_of("https://music.apple.com?x=1"), "music.apple.com");
        assert_eq!(host_of("about:blank"), "about:blank");
    }

    /// A built cab page (`WESTPLAY_UI`: the folder with `cabin.html`, as installed) served and loaded as the
    /// host does, and what it says: whether its scripts ran, and every error on the way.
    #[test]
    #[ignore = "loads a built cab page (WESTPLAY_UI)"]
    fn a_built_cab_page_runs() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        let Some(ui) = std::env::var_os("WESTPLAY_UI") else { panic!("WESTPLAY_UI: the built UI's folder") };
        // SAFETY: COM on this test's own thread, once, before anything uses it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        // A profile of its own, or the player's (WESTPLAY_PROFILE: WestPlay's `webview2` folder, WestPlay closed).
        let user_data = std::env::var_os("WESTPLAY_PROFILE").map_or_else(
            || std::env::temp_dir().join(format!("westplay-built-cab-{}", std::process::id())),
            std::path::PathBuf::from,
        );
        let stage = Stage::new(1280, 720).unwrap();
        let view = OffscreenWebView::new(&stage, 1280, 720, &user_data).unwrap();
        view.add_startup_script(
            r#"window.__errors = [];
            addEventListener('error', (e) => __errors.push('error: ' + (e.message || (e.target && (e.target.src || e.target.href)) || e.type)), true);
            addEventListener('unhandledrejection', (e) => __errors.push('rejection: ' + String(e.reason && (e.reason.stack || e.reason))));
            const error = console.error.bind(console);
            console.error = (...a) => { __errors.push('console: ' + a.map(String).join(' ')); error(...a) };"#,
        )
        .unwrap();
        view.map_folder("westplay.cabin", Path::new(&ui)).unwrap();
        view.navigate("https://westplay.cabin/cabin.html").unwrap();
        // As the host goes on (crate::run): the maps' and the player's own looks' folders, mapped as the page loads.
        for (host, name) in [("westplay.maps", "maps"), ("westplay.customize", "customize")] {
            let dir = std::env::temp_dir().join(format!("westplay-built-cab-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            view.map_folder_to_any_page(host, &dir).unwrap();
        }
        let maps = user_data.join("test-maps");
        std::fs::create_dir_all(&maps).unwrap();
        assert!(crate::cluster_webview(&stage, &view, &maps, &maps).is_err());
        let cluster = crate::cluster_webview(&stage, &view, Path::new(&ui), &maps).unwrap();
        stage.show_cluster(true).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while std::time::Instant::now() < until {
            crate::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let state = view
            .evaluate(
                r#"({ url: location.href, ready: document.readyState, root: document.getElementById('root')?.innerHTML.length,
                     shell: !!document.querySelector('.shell'), errors: window.__errors })"#,
            )
            .unwrap();
        let messages = view.take_page_messages();
        let state: serde_json::Value = serde_json::from_str(&state).unwrap();
        assert_eq!(state["errors"], serde_json::json!([]), "{state}");
        assert_eq!(state["shell"], true, "{state}");
        let drawn = cluster.evaluate("!!document.querySelector('#root .empty, #root .cluster')").unwrap();
        assert_eq!(drawn, "true", "instrument page failed to render");
        stage.remove_cluster(&cluster).unwrap();
        assert!(messages.iter().any(|message| {
            serde_json::from_str::<serde_json::Value>(message).is_ok_and(|m| m["type"] == "ready")
        }), "the cabin did not contact the host: {state}");
    }

    /// Signing out: a cookie set by a page is gone once `delete_cookies` comes back, for the page loaded right
    /// after (a profile of its own; no real sign-in).
    #[test]
    #[ignore = "runs WebView2"]
    fn a_page_loaded_after_deleting_the_cookies_has_none() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: COM on this test's own thread, once, before anything uses it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let root = std::env::temp_dir().join(format!("westplay-cookies-{}", std::process::id()));
        let site = root.join("site");
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(site.join("index.html"), "<!doctype html><title>cookies</title>").unwrap();
        let stage = Stage::new(320, 200).unwrap();
        let view = OffscreenWebView::new(&stage, 320, 200, &root.join("profile")).unwrap();
        view.map_folder("westplay.cookies", &site).unwrap();
        let pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        view.navigate("https://westplay.cookies/index.html").unwrap();
        pump(2.0);
        view.evaluate("document.cookie = 'signed=in; max-age=3600; path=/'").unwrap();
        view.navigate("https://westplay.cookies/index.html").unwrap();
        pump(1.5);
        assert!(view.evaluate("document.cookie").unwrap().contains("signed=in"), "the cookie wasn't kept");
        view.delete_cookies().unwrap();
        view.navigate("https://westplay.cookies/index.html").unwrap();
        pump(1.5);
        assert_eq!(view.evaluate("document.cookie").unwrap(), "\"\"", "a cookie outlived the sign-out");
    }

    /// The cab drawn on each of the PC's GPUs in turn (graphics.rs), in one profile, as when WestPlay moves
    /// it to another: each WebView2 started after the last one's browser has gone, the page's WebGL on the GPU
    /// asked for (its renderer names it). On a PC with one GPU it checks only that.
    #[test]
    #[ignore = "runs WebView2 on each GPU"]
    fn draws_on_the_gpu_it_is_told() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: COM on this test's own thread, once, before anything uses it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let profile = std::env::temp_dir().join(format!("westplay-gpu-{}", std::process::id()));
        let pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let renderer = "(() => { const gl = document.createElement('canvas').getContext('webgl'); \
            const info = gl.getExtension('WEBGL_debug_renderer_info'); \
            return gl.getParameter(info.UNMASKED_RENDERER_WEBGL) })()";
        let adapters = crate::graphics::adapters();
        assert!(!adapters.is_empty(), "no GPU listed");
        // Each GPU, then the first again: moving back works too.
        for adapter in adapters.iter().chain(adapters.first()) {
            draw_on(Some(crate::graphics::browser_argument(adapter.luid)));
            let stage = Stage::new(320, 200).unwrap();
            let view = OffscreenWebView::new(&stage, 320, 200, &profile).unwrap();
            view.navigate_to_string("<!doctype html><title>gpu</title>").unwrap();
            pump(2.0);
            let drawn = view.evaluate(renderer).unwrap();
            println!("asked for {}: {drawn}", adapter.name);
            // The renderer names the GPU with its PCI device id (ANGLE's "…RTX 4080 SUPER (0x00002702)…"), as the
            // adapter's id has it ("10de:2702:…").
            let device = adapter.id.split(':').nth(1).unwrap();
            assert!(
                drawn.to_lowercase().contains(&format!("(0x0000{device})")),
                "asked for {}, drawn on {drawn}",
                adapter.name
            );
            drop(view);
            drop(stage);
            pump(0.5);
            wait_for_browsers(std::time::Duration::from_secs(10));
        }
        draw_on(None);
    }

    /// The truck's speakers (cab_sound.js) follow a page that plays from one element, then another, then the
    /// first again (as Spotify's player does around a pause): the sound goes on through them, never silent.
    /// Plain audio, a tone, in a profile of its own; muted (the speakers still measure it).
    #[test]
    #[ignore = "runs WebView2"]
    fn the_speakers_follow_a_page_back_to_an_element_it_played_before() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: COM on this test's own thread, once, before anything uses it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let root = std::env::temp_dir().join(format!("westplay-speakers-switch-{}", std::process::id()));
        let site = root.join("site");
        std::fs::create_dir_all(&site).unwrap();
        // Ten seconds of a 440 Hz tone, 16-bit mono at 44.1 kHz.
        let rate = 44_100u32;
        let samples: Vec<u8> = (0..rate * 10)
            .flat_map(|i| {
                (((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 12_000.0) as i16).to_le_bytes()
            })
            .collect();
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for value in [16u32, 1 | (1 << 16), rate, rate * 2, 2 | (16 << 16)] {
            wav.extend_from_slice(&value.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(&samples);
        std::fs::write(site.join("tone.wav"), wav).unwrap();
        let speakers = serde_json::to_string(&crate::speakers::in_truck("scania.s_2016").unwrap()).unwrap();
        std::fs::write(
            site.join("index.html"),
            format!(
                "<!doctype html><audio id=a src=tone.wav loop></audio><audio id=b src=tone.wav loop></audio><script>{}\n\
                 let now = null\n\
                 const cab = window.westplayCabSound(() => now)\n\
                 cab.speakers({speakers})\n\
                 cab.head({{ x: -0.47, y: 1.33, z: 0.32, heading: 0, pitch: 0 }})\n\
                 window.playFrom = (id) => {{ for (const e of document.querySelectorAll('audio')) e.pause(); now = document.getElementById(id); now.play(); cab.tick() }}\n\
                 setInterval(() => cab.tick(), 250)\n\
                 window.level = () => cab.level()\n\
                 </script>",
                include_str!("cab_sound.js")
            ),
        )
        .unwrap();
        let stage = Stage::new(320, 200).unwrap();
        let view = OffscreenWebView::new(&stage, 320, 200, &root.join("profile")).unwrap();
        view.set_muted(true).unwrap();
        view.map_folder("westplay.speakers", &site).unwrap();
        let pump = |seconds: f64| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
            while std::time::Instant::now() < until {
                crate::pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        view.navigate("https://westplay.speakers/index.html").unwrap();
        pump(2.0);
        let mut heard = Vec::new();
        for id in ["a", "b", "a"] {
            view.evaluate(&format!("playFrom('{id}')")).unwrap();
            pump(1.5);
            let level = view.evaluate("JSON.stringify(window.level() ?? null)").unwrap();
            println!("playing from {id}: {level}");
            let ears: Vec<f64> = serde_json::from_str::<String>(&level)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            heard.push(ears.iter().take(2).any(|ear| *ear > 0.0005));
        }
        assert_eq!(heard, [true, true, true], "silent through the speakers at some point (a, b, then a again)");
    }

    #[test]
    fn fits_a_small_view_in_its_own_shape() {
        // A 16:9 card on a 16:9 screen: the whole screen, shrunk.
        assert_eq!(fitted((1280, 720), 142, 80), (1278, 720, 80.0 / 720.0));
        // A 16:9 card on a squarer screen: as wide as the screen, in the card's shape.
        let (w, h, scale) = fitted((1024, 768), 160, 90);
        assert_eq!((w, h), (1024, 576));
        assert!((w as f32 * scale - 160.0).abs() < 0.5 && (h as f32 * scale - 90.0).abs() < 0.5);
        // Never grown past the screen, nor shrunk below the view's own size.
        assert_eq!(fitted((1280, 720), 2000, 1000).2, 1.0);
    }
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
    };

    #[test]
    fn reloads_after_the_page_fails_and_starts_over_after_the_browser_does() {
        assert_eq!(failure_of(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED), Some(Failure::Page));
        assert_eq!(failure_of(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE), Some(Failure::Page));
        assert_eq!(failure_of(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED), Some(Failure::Browser));
        // WebView2 restarts its GPU process itself, and nothing of the page goes with it.
        assert_eq!(failure_of(COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED), None);
        // A frame's own process: only that iframe, and outranked by the page's failure.
        assert_eq!(failure_of(COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED), Some(Failure::Frame));
        assert_eq!(Some(Failure::Frame).max(Some(Failure::Page)), Some(Failure::Page));
        // The browser failing outranks the page failing.
        assert_eq!(Some(Failure::Page).max(Some(Failure::Browser)), Some(Failure::Browser));
    }
}
