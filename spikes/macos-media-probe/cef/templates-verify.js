(async epoch => {
  const by = id => document.getElementById(id)
  const title = '晨间模板 🧪'
  const prefix = '你好，{{name}}！\n第二行 ☀️' + '界'.repeat(2700)
  const body = prefix + '.'.repeat(8192 - new TextEncoder().encode(prefix).length)
  const sample = '小林 🦊'
  const output = body.replace('{{name}}', sample)
  const wait = async check => {
    const until = performance.now() + 5000
    while (!check()) {
      if (performance.now() >= until) throw Error()
      await new Promise(resolve => setTimeout(resolve, 15))
    }
  }
  const edit = (field, value) => {
    field.value = value
    field.dispatchEvent(new Event('input', {bubbles:true}))
  }
  try {
    if ('webkit' in window || !window.uipilotPluginPanel || window.uipilotPluginWindow) throw Error()
    await wait(() => !by('new').disabled)
    const colors = getComputedStyle(document.documentElement)
    if (colors.getPropertyValue('--uipilot-color-surface').trim() !== (epoch === 1 ? '#ffffff' : '#0d0d0d')) throw Error()
    const rows = () => by('list').querySelectorAll('button')
    if (epoch === 1) {
      if (rows().length) throw Error()
      if (!(document.activeElement === by('title') && ['Q', title].includes(by('title').value))) by('new').click()
      if (by('title').value !== title) edit(by('title'), title)
      edit(by('body'), body)
      by('preview').click()
      await wait(() => by('variables').querySelector('input') && !by('preview').disabled)
      edit(by('variables').querySelector('input'), sample)
    } else {
      if (rows().length !== 1 || rows()[0].textContent !== title) throw Error()
      rows()[0].click()
      await wait(() => by('body').value === body && by('title').value === title &&
        by('variables').querySelector('input')?.value === sample && !by('preview').disabled &&
        by('draft-state').textContent === '已保存 · 版本 1')
    }
    by('preview').click()
    await wait(() => by('output').value === output && !by('save').disabled)
    if (epoch === 1) {
      by('save').click()
      await wait(() => by('draft-state').textContent === '已保存 · 版本 1' &&
        rows().length === 1 && rows()[0].textContent === title)
    }
    document.title = 'cef-sdk-checked'
  } catch { document.title = 'cef-sdk-failed' }
})
