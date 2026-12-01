let assetStep = 'document';
(async () => {
  const panel = location.protocol === 'uipilot-panel:'
  if (!isSecureContext || !document.querySelector(panel ? '#editor' : '#instance') ||
      window.uipilotPluginPanel || window.uipilotPluginWindow) throw Error()
  assetStep = 'styles'
  if (![...document.styleSheets].length ||
      ![...document.styleSheets].every(sheet => sheet.href.startsWith(location.origin+'/') && sheet.cssRules.length)) throw Error()
  assetStep = 'modules'
  if (panel) {
    const ids = [...document.querySelectorAll('#actions-list [data-action-id]')].map(b => b.dataset.actionId)
    if (ids.join(',') !== 'preview,save,new,reload') throw Error()
  }
  assetStep = 'missing'
  const missing = document.createElement('link'); missing.rel='stylesheet'; missing.href='./absent.css'
  await new Promise((resolve,reject) => {
    missing.onerror=resolve; missing.onload=reject; document.head.append(missing)
  })
  assetStep = 'foreign'
  const foreign = document.createElement('link')
  const styleViolation = new Promise(resolve => {
    document.addEventListener('securitypolicyviolation', event => {
      if (event.disposition === 'enforce' && event.effectiveDirective.startsWith('style-src')) resolve()
    })
  })
  foreign.rel = 'stylesheet'
  foreign.href = location.protocol+'//unowned.invalid/dist/foreign.css'
  await new Promise((resolve,reject) => {
    foreign.onerror=resolve; foreign.onload=reject; document.head.append(foreign)
  })
  await styleViolation
  assetStep = 'csp'
  const violation = new Promise(resolve => document.addEventListener('securitypolicyviolation', e => {
    if (e.effectiveDirective === 'connect-src' && e.disposition === 'enforce') resolve()
  }))
  let denied=false
  try { await fetch(location.href) } catch { denied=true }
  if (!denied) throw Error()
  await violation
  document.title='cef-content-checked'
})().catch(() => { document.title='cef-content-failed-'+assetStep })
