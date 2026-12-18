// Keep all account entry and consent on Kuwo's own site. The host waits for its authenticated session.
;(() => {
  if (window.top !== window || location.origin !== 'https://www.kuwo.cn' || location.pathname !== '/') return
  let opened = false
  function openLogin() {
    if (opened || document.readyState === 'loading') return
    if (document.querySelector('.reg_login .login')?.getClientRects().length) {
      clearInterval(timer)
      return
    }
    const login = document.querySelector('.head .reg_text span')
    if (login?.textContent.trim() !== '登录') return
    opened = true
    clearInterval(timer)
    login.click()
  }
  const timer = setInterval(openLogin, 300)
  document.addEventListener('DOMContentLoaded', openLogin, { once: true })
  openLogin()
})()
