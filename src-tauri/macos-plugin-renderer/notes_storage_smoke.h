#pragma once
// The QA host sends this fixed test only to the temporary inventory's Notes document.
constexpr char kNotesStorageCheck[] = R"js((async () => {
  const panel = window.uipilotPluginPanel
  const status = message => panel.setStatus({message})
  try {
    const field = document.querySelector('#editor-content')
    const expected = 'Qa note:引号"\\🙂\n'.repeat(1024)
    const option = document.querySelector('.note-select')
    if (option) {
      option.click()
      if (field.value !== expected) throw Error()
      await status('QaNotesReopened')
      return
    }
    document.querySelector('#new-btn').click()
    document.querySelector('#new-title-input').value = 'CEF QA'
    document.querySelector('#new-form').requestSubmit()
    // Wait for creation to reach the ordinary Notes storage and editor.
    const created = await panel.storage.get('notes.entries')
    if (created?.[0]?.title !== 'CEF QA') throw Error()
    field.focus()
    field.value = expected
    field.dispatchEvent(new Event('input', {bubbles:true}))
    field.dispatchEvent(new KeyboardEvent('keydown', {key:'s', metaKey:true, bubbles:true, cancelable:true}))
    if ((await panel.storage.get('notes.entries'))?.[0]?.content !== expected) throw Error()
    await status('QaNotesLargeEdit')
    const near = 'q'.repeat(5 * 1024 * 1024 - 64 * 1024)
    await panel.storage.set('qa.large', near)
    if ((await panel.storage.get('qa.large')) !== near) throw Error()
    await status('QaStoreNearQuota')
    let rejected = false
    try { await panel.storage.set('qa.extra', 'e'.repeat(128 * 1024)) }
    catch (e) { rejected = e.name === 'QuotaExceeded' }
    if (!rejected || (await panel.storage.get('qa.large')) !== near || (await panel.storage.get('qa.extra')) !== null) throw Error()
    await panel.storage.remove('qa.large')
    if ((await panel.storage.get('qa.large')) !== null) throw Error()
    await status('QaStoreQuotaRecovery')
  } catch { await status('QaStoreFailed') }
})())js";

constexpr char kWindowStorageCheck[] = R"js((async () => {
  const storage = window.uipilotPluginWindow.storage
  let receipt = 'failed'
  try {
    const expected = 'windowscope'.repeat(1024)
    await storage.set('qa.large', expected)
    if ((await storage.get('qa.large')) !== expected) throw Error()
    await storage.remove('qa.large')
    if ((await storage.get('qa.large')) !== null) throw Error()
    receipt = 'passed'
  } finally { await storage.set('qa.receipt', receipt) }
})())js";
