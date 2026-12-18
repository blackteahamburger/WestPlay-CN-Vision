//! The cabin has its own sign-in surface. Only the desktop Accounts panel opens SignInWindow.
//! Reuse Safari's handling of pop-ups, script dialogs and external schemes, with the player's profile.

use super::{Dialog, Events, ICoreWebView2Environment, Key, OffscreenWebView, Rect, Stage, follow, key_events};
use crate::{
    PageMessage, apple_music, bilibili, netease_layer, pointer, qq_music, signin, spotify, weblogin, webview, youtube,
    youtube_music,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PWSTR};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Service {
    Youtube,
    YoutubeMusic,
    Spotify,
    SpotifySignUp,
    AppleMusic,
    Bilibili,
    QqMusic,
    Kugou,
    Kuwo,
}

impl Service {
    fn site(self) -> &'static signin::Site {
        match self {
            Self::Youtube => &signin::YOUTUBE,
            Self::YoutubeMusic => &signin::YOUTUBE_MUSIC,
            Self::Spotify => &signin::SPOTIFY,
            Self::SpotifySignUp => &signin::SPOTIFY_SIGN_UP,
            Self::AppleMusic => &signin::APPLE_MUSIC,
            Self::Bilibili => &signin::BILIBILI,
            Self::QqMusic => weblogin::Site::QqMusic.sign_in(),
            Self::Kugou => &signin::KUGOU,
            Self::Kuwo => &signin::KUWO,
        }
    }

    pub(crate) fn requested(message: &PageMessage) -> Option<Self> {
        Some(match message {
            PageMessage::Youtube { command: youtube::Command::SignIn } => Self::Youtube,
            PageMessage::YoutubeMusic { command: youtube_music::Command::SignIn } => Self::YoutubeMusic,
            PageMessage::Spotify { command: spotify::Command::SignIn } => Self::Spotify,
            PageMessage::Spotify { command: spotify::Command::SignUp } => Self::SpotifySignUp,
            PageMessage::AppleMusic { command: apple_music::Command::SignIn } => Self::AppleMusic,
            PageMessage::Bilibili { command: bilibili::Command::SignIn } => Self::Bilibili,
            PageMessage::QqMusic { command: qq_music::Command::SignIn } => Self::QqMusic,
            PageMessage::KugouSignIn => Self::Kugou,
            PageMessage::KuwoSignIn => Self::Kuwo,
            _ => return None,
        })
    }

    fn app(self) -> &'static str {
        match self {
            Self::Youtube => "youtube",
            Self::YoutubeMusic => "youtubeMusic",
            Self::Spotify | Self::SpotifySignUp => "spotify",
            Self::AppleMusic => "music",
            Self::Bilibili => "bilibili",
            Self::QqMusic => "qqMusic",
            Self::Kugou => "kugou",
            Self::Kuwo => "kuwo",
        }
    }

    fn viewport(self) -> (i32, i32) {
        signin::login_viewport(self.site()).unwrap_or(match self {
            // The 900-pixel login card sits inside a fixed 1100-pixel wrapper.
            Self::Bilibili => (1120, 600),
            Self::AppleMusic => (800, 660),
            _ => (470, 600),
        })
    }
}

#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub(crate) enum Command {
    Show { area: Rect },
    Hide,
    Back,
    Reload,
    Close,
    Type { text: String },
    Key { key: Key },
    Answer { accept: bool, text: Option<String> },
}

struct Page {
    view: OffscreenWebView,
    events: Rc<RefCell<Events>>,
    field: bool,
    signed_in: bool,
    address: String,
}

impl Page {
    fn new(
        stage: &Stage,
        cabin: &OffscreenWebView,
        environment: ICoreWebView2Environment,
        script: Option<&str>,
    ) -> Result<Self, webview::Error> {
        let view = OffscreenWebView::in_environment(stage, 800, 640, environment)?;
        view.show(false)?;
        view.set_background(255, 255, 255)?;
        view.set_muted(true)?;
        let events = Rc::new(RefCell::new(Events::default()));
        follow(view.core(), &events)?;
        view.devtools("Emulation.setFocusEmulationEnabled", r#"{"enabled":true}"#)?;
        view.add_startup_script(include_str!("login_field.js"))?;
        if let Some(script) = script {
            view.add_startup_script(script)?;
        }
        stage.add_below(&view, cabin)?;
        Ok(Self { view, events, field: false, signed_in: false, address: String::new() })
    }

    fn update(&mut self, site: &signin::Site) -> bool {
        let mut events = self.events.borrow_mut();
        let mut changed = std::mem::take(&mut events.changed);
        if changed {
            let mut value = PWSTR::null();
            // SAFETY: Source returns an owned string while the WebView is alive.
            if unsafe { self.view.core().Source(&mut value) }.is_ok() && !value.is_null() {
                let address = webview2_com::CoTaskMemPWSTR::from(value).to_string();
                if self.address != address {
                    self.address = address;
                    self.field = false;
                    self.signed_in = false;
                }
            }
        }
        if events.dialog.is_some() && !events.dialog_told {
            events.dialog_told = true;
            changed = true;
        }
        for message in self.view.take_page_messages() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&message)
                && let Some(field) = value.get("loginField").and_then(|v| v.as_bool())
            {
                changed |= field != self.field;
                self.field = field;
            } else if self.address.starts_with(site.home) && signin::says_signed_in(&message) {
                self.signed_in = true;
            }
        }
        changed
    }

    fn answer(&self, accept: bool, text: Option<&str>) {
        let dialog = self.events.borrow_mut().dialog.take();
        if let Some((args, deferral, dialog)) = dialog {
            // SAFETY: complete the outstanding request exactly once, on its WebView's STA.
            unsafe {
                if accept {
                    if dialog.kind == "prompt" {
                        let _ = args.SetResultText(&HSTRING::from(text.unwrap_or("")));
                    }
                    let _ = args.Accept();
                }
                let _ = deferral.Complete();
            }
        }
    }

    fn remove(self, stage: &Stage) {
        let _ = self.view.show(false);
        self.answer(false, None);
        let opened = std::mem::take(&mut self.events.borrow_mut().opened);
        for (args, deferral) in opened {
            // SAFETY: cancelled pop-ups must not fall through to a native window.
            unsafe {
                let _ = args.SetHandled(true);
                let _ = deferral.Complete();
            }
        }
        let _ = stage.remove(&self.view);
    }
}

pub(crate) enum Outcome {
    Pending,
    Closed,
    Retry,
    SignedIn,
    QqSession(String),
}

pub(crate) struct Login {
    pub id: u32,
    pub service: Service,
    pages: Vec<Page>,
    area: Option<Rect>,
    zoom: f64,
    dirty: bool,
    closed: bool,
    retry: bool,
    next_check: Instant,
}

impl Login {
    pub fn open(
        id: u32,
        service: Service,
        stage: &Stage,
        cabin: &OffscreenWebView,
        environment: Result<ICoreWebView2Environment, webview::Error>,
    ) -> Self {
        let site = service.site();
        let page = environment.and_then(|env| Page::new(stage, cabin, env, site.page_says));
        let mut pages = Vec::new();
        if let Ok(page) = page {
            // These dedicated profiles may still hold cookies after the player signed
            // out or its session expired. Don't resubmit the old session as a new login.
            let ready = !matches!(service, Service::Kugou | Service::Kuwo | Service::QqMusic)
                || page.view.delete_cookies().is_ok();
            if ready && page.view.navigate(site.sign_in).is_ok() {
                pages.push(page);
            } else {
                page.remove(stage);
            }
        }
        Self {
            id,
            service,
            pages,
            area: None,
            zoom: 1.0,
            dirty: true,
            closed: false,
            retry: false,
            next_check: Instant::now(),
        }
    }

    pub fn web_area(&self) -> Option<pointer::WebArea<'_>> {
        let page = self.pages.last()?;
        let area = self.area?;
        if page.events.borrow().dialog.is_some() || self.closed {
            return None;
        }
        Some(pointer::WebArea {
            view: &page.view,
            area,
            covers: &[],
            zoom: self.zoom,
            scale: self.zoom.min(1.0) as f32,
        })
    }

    fn place(&mut self) {
        let Some(page) = self.pages.last() else { return };
        let Some(area) = self.area.filter(|_| page.events.borrow().dialog.is_none()) else {
            let _ = page.view.show(false);
            return;
        };
        let (width, height) = (area.width.round().max(1.0) as u32, area.height.round().max(1.0) as u32);
        let (w, h) = if self.pages.len() == 1 { self.service.viewport() } else { (520, 620) };
        let zoom = (f64::from(width) / f64::from(w)).min(f64::from(height) / f64::from(h)).clamp(0.1, 3.0);
        // Chromium clamps the device scale on very small screens. Lay out at the site's
        // minimum size there and shrink the whole visual, including its mouse coordinates.
        let scale = zoom.min(1.0);
        let room = ((f64::from(width) / scale).ceil() as u32, (f64::from(height) / scale).ceil() as u32);
        let _ = page.view.fit(room, area.x, area.y, width, height);
        self.zoom = if page.view.set_rasterization_scale(zoom.max(1.0)).is_ok() { zoom } else { scale };
        let _ = page.view.show(true);
    }

    fn pop(&mut self, stage: &Stage) {
        if let Some(page) = self.pages.pop() {
            page.remove(stage);
        }
        self.closed = self.pages.is_empty();
        self.dirty = true;
        self.place();
    }

    pub fn command(&mut self, stage: &Stage, command: Command) {
        match command {
            Command::Close => self.closed = true,
            Command::Show { area } => {
                self.area = Some(area);
                self.place();
            }
            Command::Hide => {
                self.area = None;
                self.place();
            }
            Command::Reload if self.pages.is_empty() => self.retry = true,
            _ => {
                let Some(page) = self.pages.last() else { return };
                match command {
                    Command::Back if self.pages.len() > 1 => self.pop(stage),
                    Command::Back => {
                        let _ = page.view.back();
                    }
                    Command::Reload => {
                        let _ = page.view.reload();
                    }
                    Command::Answer { accept, text } => {
                        page.answer(accept, text.as_deref());
                        self.dirty = true;
                        self.place();
                    }
                    Command::Type { text } if page.field => {
                        let _ = page.view.devtools("Input.insertText", &serde_json::json!({"text":text}).to_string());
                    }
                    Command::Key { key } if page.field => {
                        for event in key_events(key) {
                            let _ = page.view.devtools("Input.dispatchKeyEvent", &event);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn close(self, stage: &Stage) {
        for page in self.pages.into_iter().rev() {
            page.remove(stage);
        }
    }

    fn open_children(&mut self, stage: &Stage, cabin: &OffscreenWebView) {
        // A provider may rely on opener.postMessage() and window.close(). Give it a real
        // WebView from the same environment, never a redirect in the opener or a system window.
        for index in 0..self.pages.len() {
            let opened = std::mem::take(&mut self.pages[index].events.borrow_mut().opened);
            for (args, deferral) in opened {
                let environment = self.pages[index].view.environment().clone();
                let made = (self.pages.len() < 8).then(|| Page::new(stage, cabin, environment, None));
                // SAFETY: both views are on this STA and the request remains deferred.
                unsafe {
                    let _ = args.SetHandled(true);
                    if let Some(Ok(page)) = made {
                        if args.SetNewWindow(page.view.core()).is_ok() {
                            if let Some(previous) = self.pages.last() {
                                let _ = previous.view.show(false);
                            }
                            self.pages.push(page);
                            self.dirty = true;
                            self.place();
                        } else {
                            page.remove(stage);
                        }
                    }
                    let _ = deferral.Complete();
                }
            }
        }
    }

    fn report(&self, cabin: &OffscreenWebView) -> bool {
        let page = self.pages.last();
        let events = page.map(|p| p.events.borrow());
        let host = page.map_or("", |p| displayed_host(&p.address));
        let dialog: Option<&Dialog> = events.as_ref().and_then(|e| e.dialog.as_ref().map(|item| &item.2));
        let state = serde_json::json!({
            "id": self.id, "app": self.service.app(), "host": host,
            "back": self.pages.len() > 1 || page.is_some_and(|p| p.view.can_go_back()),
            "loading": events.as_ref().is_some_and(|e| e.loading || !e.painted),
            "failed": events.as_ref().is_none_or(|e| e.failed.is_some()),
            "field": dialog.is_none() && page.is_some_and(|p| p.field),
            "dialog": dialog
        });
        cabin.post_json(&serde_json::json!({"type":"cabinLogin", "state":state}).to_string()).is_ok()
    }

    pub fn tick(&mut self, stage: &Stage, cabin: &OffscreenWebView) -> Outcome {
        if self.closed {
            return Outcome::Closed;
        }
        if self.retry {
            return Outcome::Retry;
        }
        self.open_children(stage, cabin);
        while self.pages.len() > 1 && self.pages.last().is_some_and(|p| p.events.borrow().closed) {
            self.pop(stage);
        }
        // A provider can close its own window immediately after setting the session.
        // Check the root one last time before releasing its cookie manager.
        let finishing = self.pages.first().is_some_and(|p| p.events.borrow().closed);
        let site = self.service.site();
        if self.pages.iter().any(|page| page.view.take_failure().is_some()) {
            // Leave a retry button in the cabin instead of repeatedly starting a failing browser.
            for page in self.pages.drain(..).rev() {
                page.remove(stage);
            }
            self.dirty = true;
        }
        for page in &mut self.pages {
            self.dirty |= page.update(site);
        }
        if self.dirty {
            self.dirty = !self.report(cabin);
        }
        let Some(root) = self.pages.first() else { return Outcome::Pending };
        if matches!(self.service, Service::Kugou | Service::Kuwo | Service::QqMusic) {
            // The site's callback and its account cookies can arrive in different frames.
            // Never accept a guest session or pass credentials to the cabin UI.
            if finishing || Instant::now() >= self.next_check {
                self.next_check = Instant::now() + Duration::from_secs(2);
                if let Some(cookies) = signin::SignInWindow::cookies_of(root.view.core(), site) {
                    if self.service == Service::QqMusic && weblogin::has_account_cookie(&cookies) {
                        return Outcome::QqSession(cookies);
                    }
                    if self.service == Service::Kugou && netease_layer::accept_kugou_session(&cookies) {
                        return Outcome::SignedIn;
                    }
                    if self.service == Service::Kuwo && netease_layer::accept_kuwo_session(&cookies) {
                        return Outcome::SignedIn;
                    }
                }
            }
        } else {
            let events = root.events.borrow();
            let ready = events.painted && !events.loading && events.failed.is_none();
            if root.signed_in
                || (ready
                    && site.page_says.is_none()
                    && signin::progress_at(site, &root.address) == signin::Progress::SignedIn)
            {
                return Outcome::SignedIn;
            }
        }
        if finishing { Outcome::Closed } else { Outcome::Pending }
    }
}

// Do not forward the path, query, URL credentials or fragment from an OAuth callback.
fn displayed_host(address: &str) -> &str {
    if address.starts_with("https://") || address.starts_with("http://") { webview::host_of(address) } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cabin_sign_in_commands_do_not_reach_desktop_handlers() {
        for (kind, action, expected) in [
            ("youtube", "signIn", Service::Youtube),
            ("youtubeMusic", "signIn", Service::YoutubeMusic),
            ("bilibili", "signIn", Service::Bilibili),
            ("spotify", "signIn", Service::Spotify),
            ("spotify", "signUp", Service::SpotifySignUp),
            ("appleMusic", "signIn", Service::AppleMusic),
            ("qqMusic", "signIn", Service::QqMusic),
            ("kugouSignIn", "signIn", Service::Kugou),
            ("kuwoSignIn", "signIn", Service::Kuwo),
        ] {
            let json = serde_json::json!({"type":kind,"command":{"action":action}});
            let message = crate::parse_page_message(&json.to_string()).unwrap_or_else(|| panic!("{kind}: {action}"));
            assert_eq!(Service::requested(&message), Some(expected));
            assert!(expected.site().sign_in.starts_with("https://"));
        }
        assert_eq!(Service::requested(&PageMessage::Ready), None);
        assert_eq!(Service::Kugou.site().sign_in, "https://www.kugou.com/");
        assert_eq!(Service::Kugou.app(), "kugou");
        assert_eq!(Service::Kuwo.site().sign_in, "https://www.kuwo.cn/");
    }

    #[test]
    fn login_bar_displays_only_the_origin_host() {
        assert_eq!(displayed_host("https://name:pwd@example.test/cb?code=secret#check"), "example.test");
        assert_eq!(displayed_host("data:text/plain,secret"), "");
        assert_eq!(displayed_host("about:blank"), "");
    }

    #[test]
    #[ignore = "runs WebView2 using a disposable profile and a local test page"]
    fn in_cab_popup_keeps_its_opener_and_returns_to_it() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: this test and all WebView calls run on one STA.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        let root = std::env::temp_dir().join(format!(
            "wp-in-cab-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let stage = Stage::new(1024, 640).unwrap();
        let cabin = OffscreenWebView::new(&stage, 1024, 640, &root).unwrap();
        stage.add(&cabin, true).unwrap();
        let page = Page::new(&stage, &cabin, cabin.environment().clone(), None).unwrap();
        page.view
            .navigate_to_string(
                r#"<input type="password" style="position:absolute;left:60px;top:80px;width:160px;height:40px">
            <button onclick="window.open('about:blank')">Open</button>
            <script>onmessage = e => document.title = e.data; document.title = 'ready'</script>"#,
            )
            .unwrap();
        let mut login = Login::open(42, Service::Youtube, &stage, &cabin, Err("unavailable".into()));
        assert!(login.web_area().is_none());
        login.pages.push(page);
        let show = |width, height| Command::Show { area: Rect { x: 8.0, y: 16.0, width, height } };
        login.command(&stage, show(190.0, 126.0));
        let until = |login: &mut Login, ready: &dyn Fn(&Login) -> bool| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(8) {
                crate::pump_messages();
                assert!(matches!(login.tick(&stage, &cabin), Outcome::Pending));
                if ready(login) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            panic!("condition timed out, {} page(s)", login.pages.len());
        };
        until(&mut login, &|l| l.pages[0].events.borrow().painted);
        // At this size a click in screen pixels must be transformed back to page coordinates.
        let mut mouse = pointer::Pointer::new(1024, 640);
        let scale = login.web_area().unwrap().scale;
        for phase in [crate::lan::Phase::Down, crate::lan::Phase::Up] {
            let x = (8.0 + 140.0 * scale) / 1024.0;
            let y = (16.0 + 100.0 * scale) / 640.0;
            mouse.remote_touch(phase, x, y, &cabin, login.web_area());
        }
        until(&mut login, &|l| l.pages[0].field);
        login.command(&stage, show(980.0, 580.0));
        login.command(&stage, Command::Type { text: "abc".into() });
        login.command(&stage, Command::Key { key: Key::Backspace });
        until(&mut login, &|l| {
            l.pages[0].view.evaluate("document.querySelector('input').value.length").unwrap() == "2"
        });
        login.pages[0].view.execute_script("document.querySelector('button').click()").unwrap();
        until(&mut login, &|l| l.pages.len() == 2);
        login.pages[1]
            .view
            .execute_script("if(confirm('Continue?')) { opener.postMessage('confirmed', '*'); window.close() }")
            .unwrap();
        until(&mut login, &|l| l.pages[1].events.borrow().dialog.is_some());
        assert!(login.web_area().is_none());
        login.command(&stage, Command::Answer { accept: true, text: None });
        until(&mut login, &|l| {
            l.pages.len() == 1 && l.pages[0].view.evaluate("document.title").unwrap() == r#""confirmed""#
        });
        login.command(&stage, show(320.0, 520.0));
        assert_eq!(login.web_area().unwrap().area.width, 320.0);
        login.command(&stage, Command::Hide);
        assert!(login.web_area().is_none());
        // Provider-initiated close can precede the next poll. Use only an in-memory
        // test session in this disposable profile, without contacting a service.
        login.service = Service::QqMusic;
        login.next_check = Instant::now() + Duration::from_secs(60);
        let cookies = ["uin", "qm_keyst"].map(|name| webview::Cookie {
            name: name.into(),
            value: "fixture".into(),
            domain: ".qq.com".into(),
            path: "/".into(),
            expires: -1.0,
            http_only: true,
            secure: true,
            session: true,
            same_site: 0,
        });
        login.pages[0].view.add_cookies(&cookies).unwrap();
        login.pages[0].events.borrow_mut().closed = true;
        assert!(matches!(login.tick(&stage, &cabin), Outcome::QqSession(_)));
        // An explicit cancellation must not report success.
        login.command(&stage, Command::Close);
        assert!(matches!(login.tick(&stage, &cabin), Outcome::Closed));
        login.close(&stage);
        stage.remove(&cabin).unwrap();
        drop(cabin);
        drop(stage);
        webview::wait_for_browsers(Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(root);
    }
}
