(update => {
  const text = selector => document.querySelector(selector)?.textContent
  let ok = !('webkit' in window) && document.readyState !== 'loading'
  const colors = getComputedStyle(document.documentElement)
  const dark = update.theme === 'dark'
  const expected = dark
    ? ['#07080a','#0d0d0d','#f4f4f6','#9c9c9d','#242728','#ffffff','#ff6161']
    : ['#f7f7f8','#ffffff','#171719','#6f6f74','#d9d9dc','#18191a','#c62828']
  ok &&= ['background','surface','text','text-muted','border','accent','danger'].every((name, index) =>
    colors.getPropertyValue('--uipilot-color-' + name).trim() === expected[index])
  ok &&= colors.getPropertyValue('--uipilot-font-family').includes('system-ui')
  if (location.protocol === 'uipilot-panel:' && update.data.echo !== undefined) {
    ok &&= !!window.uipilotPluginPanel && !window.uipilotPluginWindow &&
      update.data.echo === update.input && update.data.requestId === update.requestId &&
      text('#input') === update.input && text('#platform') === 'macos' &&
      text('#theme') === update.theme && text('#request') === update.requestId &&
      text('#stored') === (dark ? '首轮 🧪' : '') && update.input === (dark ? '重开 中文' : '首轮 🧪')
  } else if (location.protocol === 'uipilot-panel:') {
    const rows = document.querySelectorAll('#list button')
    ok &&= !!window.uipilotPluginPanel && !window.uipilotPluginWindow &&
      document.documentElement.dataset.theme === update.theme && text('#filter') === '筛选：'+update.input &&
      rows.length === 1 && rows[0].textContent === update.data.templates[0].title
  } else {
    ok &&= !!window.uipilotPluginWindow && !window.uipilotPluginPanel &&
      text('#input') === update.input && text('#platform') === update.platform && text('#theme') === update.theme &&
      text('#instance') === String(update.instanceNumber) && text('#return-text') === update.data.returnText
  }
  document.title = ok ? 'cef-sdk-checked' : 'cef-sdk-failed'
})
