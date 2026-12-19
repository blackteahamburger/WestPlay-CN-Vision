// Open the site's own sign-in dialog once. A user who dismisses it can still use the page.
;(function () {
  if (window !== window.top || location.hostname !== 'y.qq.com') return
  var opened = false
  var told = false
  function signedIn() {
    // The real account token is what matters: a `qm_keyst`/`qqmusic_key` cookie only exists after login;
    // anonymous visitors carry device cookies (pgv_pvid, _tme_did, ...) but no token. The site's top-bar
    // markup changes between releases, so the token cookie — not a DOM selector — decides signed-in state.
    return /(?:^|;\s*)(?:qqmusic_key|qm_keyst)=[^;]/.test(document.cookie)
  }
  function say() {
    if (told) return
    if (!signedIn()) {
      if (opened || document.readyState === 'loading') return
      const login = document.querySelector('.mod_top_login .top_login__link')
      // The server-rendered link is inert until the page attaches its click handler.
      if (login?.textContent.trim() !== '登录' || !login.onclick) return
      opened = true
      if (!document.querySelector('.login-box')?.getClientRects().length) login.click()
      return
    }
    told = true
    try {
      // The host obtains the session through WebView2 after this notification.
      window.chrome.webview.postMessage({ signedIn: true })
    } catch (e) {
      // Not in its sign-in window: nothing to tell.
    }
  }
  document.addEventListener('DOMContentLoaded', say)
  setInterval(say, 1000)
  say()
})()
