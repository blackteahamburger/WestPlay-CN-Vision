// Center the site's QR in the visible area. Leave the original controls and login flow in place.
;(() => {
  if (window.top !== window || location.origin !== 'https://passport.bilibili.com' || location.pathname !== '/login')
    return
  const style = document.createElement('style')
  style.textContent = `
    html:has(#app-main .login-scan__qrcode) {
      scrollbar-gutter: stable both-edges;
      scrollbar-width: thin;
      #app { min-width: 0; }
      #app .top-header { position: absolute; inset: 0 0 auto; height: auto; background-size: auto 100%; }
      #app .top-img { width: min(100%, 980px); height: auto; aspect-ratio: 980 / 106; background-size: 100% 100%; }
      #app-main, #app-main .login_wp { width: auto; padding: 0 !important; }
      #app-main .bread-cut_wp { position: absolute; }
      #app-main .login__main { flex-direction: column; align-items: center; }
      /* Equal space above and below the QR, with the other sign-in methods just below its instructions. */
      #app-main .login-scan {
        display: grid;
        max-width: 100%;
        grid-template-columns: minmax(0, 1fr);
        grid-template-rows: 1fr auto 1fr;
        justify-items: center;
        height: 100dvh;
        margin-bottom: calc(196px - 50dvh);
      }
      #app-main .login-scan__tv-img { align-self: end; margin-left: 0; }
      #app-main .login-scan__qrcode { margin: 0; }
      #app-main .login-scan__txt { align-self: start; margin-top: 8px; max-width: 100%; }
      #app-main .login-scan__txt_bg { max-width: 100%; background-size: contain; background-repeat: no-repeat; }
      #app-main .main__middle-line { width: min(386px, 96%); height: 1px; margin: 0 0 20px; }
      #app-main .main__right { position: relative; }
      #app-main .login-protocol { margin: 24px auto; }
      #biliMainFooter { overflow: clip; }
    }
  `
  document.addEventListener('DOMContentLoaded', () => document.head.append(style), { once: true })
  document.addEventListener('click', ({ target }) => {
    target.closest?.('.login__main .tabs_wp')?.closest('.main__right')?.scrollIntoView({ block: 'center' })
  })
})()
