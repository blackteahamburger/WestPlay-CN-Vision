//! Signing in to the sites the WebApp apps show (Bilibili, QQ Music, NetEase Cloud Music): each its own page in
//! a window of WestPlay's on the PC's desktop (a real keyboard, out of the game), on the WebView2 profile the
//! app's page in the cabin uses (`webapp::Site::profile`), so the sign-in is that app's too. Nothing of the
//! account passes through WestPlay: the page is the site's, and what it keeps (its cookies) is WebView2's, as a
//! browser's would be.
//!
//! Two of the three say nothing by their address (their sign-in is a dialog on the page itself): a script in the
//! page says when it's signed in (`page_says`, as Apple Music's does in `signin.rs`). Bilibili's sign-in is a
//! page of its own, which comes back to Bilibili once done. NetEase signs out through its local music service without
//! opening a browser window.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;

use crate::signin::{self, Progress, SignInWindow};
use crate::webapp;
use crate::AccountAction;

/// QQ Music's sign-in: a dialog of its own page, which says so once signed in.
/// The `?noplayer=1` keeps the bundled full-list extension from swapping this entry page for its own player.
const QQ_MUSIC: signin::Site = signin::Site {
    sign_in: "https://y.qq.com/?noplayer=1",
    title: "Sign in to QQ Music - WestPlay",
    home: "https://y.qq.com/",
    not_yet: None,
    page_says: Some(include_str!("qq_music_sign_in.js")),
    // `y.qq.com` itself is here too: a WeChat login keeps its token on the site's own host, where the
    // API's addresses (`c.` / `u.`) don't reach for it (2026-12-07).
    cookie_origins: &[
        "https://y.qq.com/",
        "https://c.y.qq.com/",
        "https://u.y.qq.com/",
        "https://ptlogin2.qq.com/",
        "https://graph.qq.com/",
    ],
    signing_out: false,
};

/// QQ Music's signing out: its own page for it (the player closes the window when done).
const QQ_MUSIC_OUT: signin::Site = signin::Site {
    sign_in: "https://y.qq.com/portal/profile.html",
    title: "Sign out of QQ Music - WestPlay",
    home: "https://y.qq.com/",
    not_yet: None,
    page_says: Some("/* signing out: the window closing says it's done */"),
    cookie_origins: &[
        "https://y.qq.com/",
        "https://c.y.qq.com/",
        "https://u.y.qq.com/",
        "https://ptlogin2.qq.com/",
        "https://graph.qq.com/",
    ],
    signing_out: true,
};

/// NetEase Cloud Music's sign-in: a dialog of its own page, which says so once signed in.
const NETEASE: signin::Site = signin::Site {
    sign_in: "https://music.163.com/",
    title: "Sign in to NetEase Cloud Music - WestPlay",
    home: "https://music.163.com/",
    not_yet: None,
    page_says: Some(include_str!("netease_sign_in.js")),
    cookie_origins: &["https://music.163.com/"],
    signing_out: false,
};

/// Bilibili's sign-in: a page of its own (passport), coming back to Bilibili once signed in.
const BILIBILI: signin::Site = signin::Site {
    sign_in: "https://passport.bilibili.com/login?gourl=https%3A%2F%2Fwww.bilibili.com%2F",
    title: "Sign in to Bilibili - WestPlay",
    home: "https://www.bilibili.com/",
    not_yet: None,
    page_says: None,
    cookie_origins: &["https://passport.bilibili.com/"],
    signing_out: false,
};

/// Bilibili's signing out: its own page for it.
const BILIBILI_OUT: signin::Site = signin::Site {
    sign_in: "https://passport.bilibili.com/logout",
    title: "Sign out of Bilibili - WestPlay",
    home: "https://www.bilibili.com/",
    not_yet: None,
    page_says: Some("/* signing out: the window closing says it's done */"),
    cookie_origins: &["https://passport.bilibili.com/"],
    signing_out: true,
};

/// Which of the three sites.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Site {
    Bilibili,
    QqMusic,
    Netease,
}

impl Site {
    pub const ALL: [Site; 3] = [Site::Bilibili, Site::Netease, Site::QqMusic];

    /// The app in the cabin whose page it is (`webapp.rs`).
    pub fn app(self) -> webapp::Site {
        match self {
            Site::Bilibili => webapp::Site::Bilibili,
            Site::QqMusic => webapp::Site::QqMusic,
            Site::Netease => webapp::Site::Netease,
        }
    }

    /// Its sign-in page, in a window on the desktop.
    pub(crate) fn sign_in(self) -> &'static signin::Site {
        match self {
            Site::Bilibili => &BILIBILI,
            Site::QqMusic => &QQ_MUSIC,
            Site::Netease => &NETEASE,
        }
    }

    /// NetEase's account lives in the local music service.
    fn sign_out(self) -> Option<&'static signin::Site> {
        match self {
            Site::Bilibili => Some(&BILIBILI_OUT),
            Site::QqMusic => Some(&QQ_MUSIC_OUT),
            Site::Netease => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Site::Bilibili => 0,
            Site::QqMusic => 1,
            Site::Netease => 2,
        }
    }

    /// Its id in the status (`Logins`' field names).
    fn id(self) -> &'static str {
        match self {
            Site::Bilibili => "bilibili",
            Site::QqMusic => "qqMusic",
            Site::Netease => "netease",
        }
    }
}

/// One site's sign-in, for the companion's status.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    /// Whether it's signed in (`None`: not known, nothing asked of it this run).
    pub signed_in: Option<bool>,
    /// Its window is open on the desktop (signing in, out, or its page to look at).
    pub signing_in: bool,
}

/// The three, as the companion shows them.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Logins {
    pub bilibili: Login,
    pub qq_music: Login,
    pub netease: Login,
}

/// What a window did since the last call: a sign-in done (the app's page loads again, signed in), a sign-out
/// done, or just closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    SignedIn,
    SignedOut,
    Closed,
}

/// The three sites' sign-ins, as they are this run: their windows (one at a time each), and whether each is
/// signed in.
pub struct WebLogins {
    data_dir: PathBuf,
    windows: [RefCell<Option<SignInWindow>>; 3],
    /// A sign-out pending delivery to the host, with or without a window.
    signing_out: [Cell<bool>; 3],
    signed_in: [Cell<bool>; 3],
    /// It was asked to sign in or out this run (before that, whether it's signed in isn't known).
    asked: [Cell<bool>; 3],
    /// The cookie string the sign-in window's page sent when it said it's signed in, last one per site.
    last_cookies: [RefCell<Option<String>>; 3],
    /// When a half session was first seen and how many times it's been looked at since: the window is
    /// held open a moment (at most [`HALF_SESSION_WAIT`]) to let the account's own cookies land.
    settled: [Cell<Option<(std::time::Instant, u8)>>; 3],
}

/// How long a window whose captured cookies are half a login is held open for a second look.
const HALF_SESSION_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Whether a captured string carries QQ Music's own account cookies: without `uin` the site reads the
/// session as nobody, however many of its keys came along (`GetLoginUserInfo` 1000, `AddSonglist` 500026
/// — the half session of 2026-12-01).
///
/// A WeChat login (`微信扫码` on y.qq.com) is a whole login without one: it keeps the account as
/// `wxuin`/`wxopenid`, so waiting for a `uin` that login never sets ended on a session the player's log
/// called half a login and the "我的" page answered with nothing but its header (2026-12-07).
pub(crate) fn has_account_cookie(cookies: &str) -> bool {
    let has = |name: &str| {
        cookies.split(';').any(|pair| {
            pair.trim()
                .split_once('=')
                .is_some_and(|(key, value)| key.trim() == name && !value.trim().is_empty())
        })
    };
    let account = has("uin") || has("wxuin") || has("wxopenid");
    account && (has("qm_keyst") || has("qqmusic_key"))
}

impl WebLogins {
    /// The sign-ins of `data_dir`'s WebView2 profiles (those the apps' pages use: `webapp::Site::profile`).
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            windows: Default::default(),
            signing_out: Default::default(),
            signed_in: Default::default(),
            asked: Default::default(),
            last_cookies: Default::default(),
            settled: Default::default(),
        }
    }


    /// Carries out the companion's request: its sign-in page in a window on the desktop, or its page to sign out
    /// on. A window already open is brought to the front. `environment` is the site's page running in the cabin
    /// (WebView2's own page cookies then, no second environment on its profile), where it is.
    pub fn command(&self, which: Site, action: AccountAction, environment: Option<&ICoreWebView2Environment>) {
        match action {
            AccountAction::SignIn => self.open(which, which.sign_in(), environment),
            AccountAction::SignOut => match which.sign_out() {
                Some(site) => self.open(which, site, environment),
                None => {
                    // Discard a pending login before it can restore the account on the next poll.
                    let index = which.index();
                    self.windows[index].borrow_mut().take();
                    self.last_cookies[index].borrow_mut().take();
                    self.signing_out[index].set(true);
                }
            },
            // Its page can't say without being opened: nothing to carry out.
            AccountAction::Check => {}
        }
    }

    fn open(&self, which: Site, site: &'static signin::Site, open_in: Option<&ICoreWebView2Environment>) {
        let index = which.index();
        if let Some(window) = self.windows[index].borrow().as_ref() {
            window.bring_forward();
            return;
        }
        let environment = match open_in {
            Some(environment) => environment.clone(),
            None => {
                let user_data = self.data_dir.join(which.app().profile());
                match crate::webview::environment_for(&user_data) {
                    Ok(environment) => environment,
                    Err(e) => {
                        log!("[{}] its sign-in window can't open: {e}", which.id());
                        return;
                    }
                }
            }
        };
        let out = site.signing_out;
        match SignInWindow::open(&environment, site) {
            Ok(window) => {
                self.signing_out[index].set(out);
                self.settled[index].set(None);
                *self.windows[index].borrow_mut() = Some(window);
                log!("[{}] {} window open: {}", which.id(), if out { "sign-out" } else { "sign-in" }, site.sign_in);
            }
            Err(e) => log!("[{}] its sign-in window can't open: {e}", which.id()),
        }
    }

    /// Where the windows are at since the last call (each taken off the list as it's done with).
    pub fn take_reports(&self) -> Vec<(Site, Done)> {
        let mut done = Vec::new();
        for which in Site::ALL {
            let index = which.index();
            let progress = match self.windows[index].borrow().as_ref() {
                Some(window) => window.progress(),
                None if self.signing_out[index].get() => Progress::Closed,
                None => continue,
            };
            if !matches!(progress, Progress::SignedIn | Progress::Closed) {
                continue;
            }
            // Take the page's cookie string before the window goes away.
            let cookies = self.windows[index].borrow().as_ref().and_then(SignInWindow::take_cookies);
            // QQ Music's own account cookies land a beat after the page that says it's signed in: a
            // capture taken right then is half a login, and the site reads such a session as nobody.
            // Look again for a moment instead of signing in as a half (or closing the window on one).
            if progress == Progress::SignedIn
                && which == Site::QqMusic
                && cookies.as_deref().is_some_and(|one| !has_account_cookie(one))
            {
                let now = std::time::Instant::now();
                match self.settled[index].get() {
                    None => {
                        self.settled[index].set(Some((now, 0)));
                        continue;
                    }
                    Some((at, looked)) if at.elapsed() < HALF_SESSION_WAIT && looked < 60 => {
                        self.settled[index].set(Some((at, looked + 1)));
                        continue;
                    }
                    Some(_) => log!(
                        "[{}] signed in on half a session: its account's own cookies ({}) never came",
                        which.id(),
                        cookies.as_deref().map_or("none".to_owned(), |one| format!("{} chars", one.len()))
                    ),
                }
            }
            self.windows[index].borrow_mut().take();
            let out = self.signing_out[index].replace(false);
            let done_with = match (progress, out) {
                (Progress::SignedIn, false) => {
                    self.signed_in[index].set(true);
                    Done::SignedIn
                }
                (_, true) => {
                    self.signed_in[index].set(false);
                    Done::SignedOut
                }
                _ => Done::Closed,
            };
            self.asked[index].set(true);
            if matches!(done_with, Done::SignedIn) {
                log!(
                    "[{}] cookies taken: {}",
                    which.id(),
                    cookies.as_deref().map_or("none".to_owned(), |c| format!("{} chars", c.len()))
                );
                *self.last_cookies[index].borrow_mut() = cookies;
            }
            log!("[{}] {}", which.id(), match done_with {
                Done::SignedIn => "signed in",
                Done::SignedOut => "signed out",
                Done::Closed => "its window closed",
            });
            done.push((which, done_with));
        }
        done
    }

    /// The cookie string captured when `which` signed in last this run (`None`: none taken yet).
    pub fn take_cookies(&self, which: Site) -> Option<String> {
        self.last_cookies[which.index()].borrow_mut().take()
    }

    /// Tells `which`'s answer from somewhere else: Bilibili's own client knows whether its page
    /// is signed in (`bilibili.rs`), and the companion's accounts page shows what this says.
    /// Kept for the next start too, as a sign-in here is.
    pub fn tell_signed_in(&self, which: Site, signed_in: bool) {
        let index = which.index();
        self.signed_in[index].set(signed_in);
        self.asked[index].set(true);
    }

    /// The three, as the companion shows them.
    pub fn state(&self) -> Logins {
        let login = |which: Site| Login {
            signed_in: self.asked[which.index()].get().then(|| self.signed_in[which.index()].get()),
            signing_in: self.windows[which.index()].borrow().is_some(),
        };
        Logins {
            bilibili: login(Site::Bilibili),
            qq_music: login(Site::QqMusic),
            netease: login(Site::Netease),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of the three has its own site in the cabin, its own sign-in page, and its own profile (signing in
    /// to one is not signing in to another).
    #[test]
    fn each_site_is_its_own() {
        for (i, site) in Site::ALL.iter().enumerate() {
            for other in &Site::ALL[i + 1..] {
                assert_ne!(site.app().profile(), other.app().profile(), "{site:?} and {other:?}");
                assert_ne!(site.sign_in().sign_in, other.sign_in().sign_in);
                assert_ne!(site.id(), other.id());
            }
            assert_ne!(site.index(), usize::MAX);
        }
        // QQ Music's and NetEase's pages say when they're signed in; Bilibili's comes back to Bilibili.
        assert!(QQ_MUSIC.page_says.is_some());
        assert!(NETEASE.page_says.is_some());
        assert!(BILIBILI.page_says.is_none());
        assert!(BILIBILI.home.starts_with("https://www.bilibili.com/"));
        // The sign-out windows never say signed in: they end as they're closed.
        for window in Site::ALL.into_iter().filter_map(Site::sign_out) {
            assert!(window.page_says.is_some());
        }
    }

    #[test]
    fn netease_signs_out_once_without_opening_a_window() {
        let logins = WebLogins::new(Path::new("."));
        let site = Site::Netease;
        logins.tell_signed_in(site, true);
        logins.tell_signed_in(Site::QqMusic, true);
        *logins.last_cookies[site.index()].borrow_mut() = Some("pending".into());
        assert!(site.sign_out().is_none());
        logins.command(site, AccountAction::SignOut, None);
        assert!(!logins.state().netease.signing_in);
        assert_eq!(logins.take_reports(), [(site, Done::SignedOut)]);
        assert!(logins.take_reports().is_empty());
        assert!(logins.take_cookies(site).is_none());
        assert_eq!(logins.state().netease.signed_in, Some(false));
        assert_eq!(logins.state().qq_music.signed_in, Some(true));
    }

    /// Before anything is asked, nothing is known; after a sign-in window closed signed in, it is.
    #[test]
    fn knows_a_sign_in_once_its_window_says_so() {
        let logins = WebLogins::new(Path::new("."));
        let before = logins.state();
        assert_eq!(before.bilibili.signed_in, None);
        assert!(!before.bilibili.signing_in);
        logins.asked[0].set(true);
        logins.signed_in[0].set(true);
        assert_eq!(logins.state().bilibili.signed_in, Some(true));
        assert_eq!(logins.state().netease.signed_in, None, "another site's");
    }
}
