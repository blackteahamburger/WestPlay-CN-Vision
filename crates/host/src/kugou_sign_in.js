// Open the official popup once. KuGou renders the QR, refresh and confirmation in its own iframe.
;(() => {
  if (window.top !== window || location.origin !== 'https://www.kugou.com' || location.pathname !== '/') return
  let opened = false
  function openLogin() {
    if (opened || document.readyState !== 'complete') return
    if (document.querySelector('#KgPopupLoginBox #loginIframe')?.getClientRects().length) {
      clearInterval(timer)
      return
    }
    const login = document.querySelector('.cmhead1_d5._login')
    if (login?.textContent.trim() !== '登录') return
    opened = true
    clearInterval(timer)
    login.click()
  }
  const timer = setInterval(openLogin, 300)
  openLogin()
})()
