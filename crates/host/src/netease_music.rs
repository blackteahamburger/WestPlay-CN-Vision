//! NetEase Cloud Music from the host's side: what the page is told about the layer.
//!
//! The page draws the app and asks the layer itself over the loopback (`netease_layer`), so very little
//! passes through here — only what the page can't know by itself: which port the layer answered on (it
//! may not be the first one tried), and whether an account is signed in.
//!
//! Holding the account here would be the wrong shape twice over: the page must never see the cookie (it's
//! a browser context), and the layer already keeps it on disk.

use std::sync::Mutex;

/// What the host knows about the layer this run.
#[derive(Default)]
pub struct Netease {
    /// The port the layer answers on, once it has started.
    port: Mutex<Option<u16>>,
}

impl Netease {
    /// A new, unstarted layer handle.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the port the layer came up on.
    pub fn started(&self, port: u16) {
        *self.port.lock().unwrap_or_else(|e| e.into_inner()) = Some(port);
        crate::log!("[netease] the layer answers on {port}");
    }

    /// The port the layer answers on, or `None` while it isn't running.
    pub fn port(&self) -> Option<u16> {
        *self.port.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The message that tells the page where the layer is.
    ///
    /// `signedIn` and `nickname` come from the layer's own health route, asked here so the page has them
    /// in the same breath as the port (and so a page that starts late still learns them).
    pub fn message(&self) -> String {
        let port = self.port();
        let (signed_in, nickname) = match port {
            Some(port) => crate::netease_layer::health(port).unwrap_or((false, String::new())),
            None => (false, String::new()),
        };
        serde_json::json!({
            "type": "netease",
            "port": port,
            "signedIn": signed_in,
            "nickname": nickname,
        })
        .to_string()
    }
}

/// Clear only NetEase's WebView2 profile. An inactive sign-in page needs no navigation or visible window.
pub fn forget_profile(
    stage: &crate::webview::Stage,
    data_dir: &std::path::Path,
    app: Option<&crate::webapp::WebApp>,
) -> Result<(), crate::webview::Error> {
    let site = crate::webapp::Site::Netease;
    if let Some(app) = app.filter(|app| app.site() == site) {
        app.view().delete_cookies()?;
        app.command(&crate::webapp::Command::Reload)?;
    } else {
        let profile = data_dir.join(site.profile());
        if profile.is_dir() {
            crate::webview::OffscreenWebView::new(stage, 1, 1, &profile)?.delete_cookies()?;
        }
    }
    Ok(())
}

/// The service owns the account used for playback. Only a positive reply confirms sign-out.
pub fn sign_out(port: u16) -> bool {
    let worked = crate::netease_layer::post_signout(port)
        .ok()
        .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
        .is_some_and(|answer| answer["ok"] == true);
    crate::log!("[netease] sign-out asked of the layer: {}", if worked { "done" } else { "refused" });
    worked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh handle has no port: the layer hasn't started.
    #[test]
    fn a_new_handle_has_no_port() {
        assert_eq!(Netease::new().port(), None);
    }

    /// The port it's told is the port it reports.
    #[test]
    fn the_started_port_is_what_it_reports() {
        let netease = Netease::new();
        netease.started(8788);
        assert_eq!(netease.port(), Some(8788));
    }

    /// Without a layer the message still parses, and says so: a page that starts first must not break.
    #[test]
    fn the_message_without_a_layer_says_so() {
        let parsed: serde_json::Value = serde_json::from_str(&Netease::new().message()).unwrap();
        assert_eq!(parsed["type"], "netease");
        assert!(parsed["port"].is_null());
        assert_eq!(parsed["signedIn"].as_bool(), Some(false));
    }
}
