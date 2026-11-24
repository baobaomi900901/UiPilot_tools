(update => {
  const text = selector => document.querySelector(selector)?.textContent
  let ok = !('webkit' in window) && document.readyState !== 'loading'
  if (location.protocol === 'uipilot-panel:') {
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
