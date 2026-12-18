// Tell the cabin when to offer its keyboard, including for a provider's cross-origin frame.
// Never copy field contents, names or key events out of the sign-in page.
;(() => {
  const report = (active) => {
    if (window === top) window.chrome?.webview?.postMessage({ loginField: active })
    else top.postMessage({ westplayLoginField: active }, '*')
  }
  if (window === top) {
    window.addEventListener('message', ({ data }) => {
      if (typeof data?.westplayLoginField === 'boolean') report(data.westplayLoginField)
    })
  }
  const editable = (node) =>
    node?.isContentEditable ||
    (!node?.readOnly &&
      (node instanceof HTMLTextAreaElement ||
        (node instanceof HTMLInputElement && /^(text|email|number|password|search|tel|url)$/.test(node.type))))
  let typing = false
  function focus(event) {
    const next = !!editable(event.composedPath()[0])
    if (next || typing) report(next)
    typing = next
  }
  document.addEventListener('focusin', focus, true)
  document.addEventListener('pointerup', focus, true)
  document.addEventListener('focusout', () => {
    if (typing) report(false)
    typing = false
  }, true)
})()
