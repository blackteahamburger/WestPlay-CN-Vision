// Open the site's own sign-in dialog once. A user who dismisses it can still use the page.
;(function () {
  if (window !== window.top || location.hostname !== 'music.163.com') return
  var opened = false
  var told = false
  function signedIn() {
      // Its account's own token only: MUSIC_A (anonymous) and __csrf are there before anyone signs in.
      if (/(?:^|;\s*)MUSIC_U=[^;]+/.test(document.cookie)) return true
    // Else its own header: signed in, the sign-in link is gone and the account's own picture (with its name
    // beside it) is there instead (the new page's bar: owner 2026-11-02, the window never closed).
    var head = document.querySelector('.m-tophead, [class*="tophead"], header')
    if (!head) return false
    var words = (head.innerText || '').replace(/\s+/g, '')
    if (words.indexOf('登录') >= 0) return false
    return head.querySelector('img, [class*="face"], [class*="avatar"], [class*="user"]') !== null
  }
  function say() {
    if (told) return
    if (!signedIn()) {
      if (opened || document.readyState === 'loading') return
      const login = document.querySelector('.m-tophead [data-action="login"]')
      if (login?.textContent.trim() !== '登录') return
      opened = true
      if (!document.querySelector('.mrc-modal-container[role="dialog"]')?.getClientRects().length) login.click()
      return
    }
    told = true
    try {
      window.chrome.webview.postMessage({ signedIn: true })
    } catch (e) {
      // Not in its sign-in window: nothing to tell.
    }
  }
  document.addEventListener('DOMContentLoaded', say)
  setInterval(say, 1000)
  say()
})()
