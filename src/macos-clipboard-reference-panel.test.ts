// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

it('starts the unchanged clipboard reference Panel and updates its actual rows through the Mac private port', async () => {
  const pkg = 'examples/public-plugins/com.uipilot.clipboard-history/package/dist/'
  const html = new DOMParser().parseFromString(readFileSync(pkg+'panel.html','utf8'),'text/html')
  document.body.replaceChildren(...html.body.childNodes)
  const menu = ['src/context-actions-ui.js','src/panel-context-actions.js'].map(file => readFileSync(file,'utf8')).join('\n').replaceAll('export function','function')
  const script = readFileSync('src-tauri/macos-plugin-panel/bootstrap.js','utf8').replace('/*__PANEL_CONTEXT_ACTIONS__*/', () => menu)
  const imageRow = JSON.parse(readFileSync('src/test-fixtures/macos-history-image-summary.json','utf8'))
  const ops: string[] = []
  const update = {sessionEpoch:'1',requestId:'public-request-0000000000000001',input:'',theme:'dark',data:{}}
  let revision = '1', empty=false
  Object.defineProperty(window,'webkit',{configurable:true,value:{messageHandlers:{uipilotPanel:{postMessage:async (message: string) => {
    const op=message.slice('sample\n'.length)
    ops.push(op)
    if (op.startsWith('history.copy\n')) return JSON.stringify({outcome:'copied'})
    if (op.startsWith('history.remove\n') || op === 'history.clear') { empty=true; revision=String(Number(revision)+1); return '{}' }
    if (op === 'take') return JSON.stringify(update)
    if (op.startsWith('history.list\n')) return JSON.stringify({snapshot:{revision,entries:empty ? [] : [{kind:'text',id:revision,capturedAt:'2026-11-24T01:00:00Z',textPreview:'sample '+revision},{...imageRow,id:'900'}]}})
    return 'true'
  }}}}})
  new Function('window','document','return (' + script + ')("sample",true)')(window,document)
  const entry = '../examples/public-plugins/com.uipilot.clipboard-history/package/dist/panel.js'
  await import(entry)
  await vi.waitFor(() => expect(document.querySelector('#history-list')?.textContent).toContain('sample 1'))
  await vi.waitFor(() => expect(ops).toContain(JSON.stringify({sessionEpoch:'1',requestId:update.requestId})))
  const thumbnail = document.querySelector<HTMLImageElement>('img.entry-image')!
  expect(thumbnail.getAttribute('src')).toBe(imageRow.previewDataUrl)
  const imageButton = thumbnail.closest<HTMLButtonElement>('.entry-select')!
  expect(imageButton.getAttribute('aria-label')).toContain('图片')
  imageButton.click()
  document.querySelector('img.entry-image')!.closest('button')!.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true,cancelable:true}))
  await vi.waitFor(() => expect(ops).toContain('history.copy\n900'))
  expect(ops.filter(op => op === 'history.copy\n900')).toHaveLength(1)
  expect(ops.some(op => op.startsWith('status\n'))).toBe(true)
  expect(ops.indexOf('keys.ready')).toBeLessThan(ops.indexOf('ready'))
  revision='2'
  await (window as unknown as {__UIPILOT_PANEL_HISTORY_CHANGED__(): Promise<void>}).__UIPILOT_PANEL_HISTORY_CHANGED__()
  expect(document.querySelector('#history-list')?.textContent).toContain('sample 2')
  const row=document.querySelector<HTMLButtonElement>('.entry-select')!
  row.click()
  document.querySelector('.entry-select')!.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',bubbles:true,cancelable:true}))
  await vi.waitFor(() => expect(ops).toContain('history.copy\n2'))
  expect(ops.filter(op => op === 'history.copy\n2')).toHaveLength(1)
  await vi.waitFor(() => expect(ops.some(op => op.includes('已复制到剪贴板'))).toBe(true))
  document.querySelector<HTMLButtonElement>('.entry-remove')!.click()
  await vi.waitFor(() => expect(ops).toContain('history.remove\n2'))
  await vi.waitFor(() => expect(document.querySelector('.entry-select')).toBeNull())
  expect(ops).toContain('host.focus')
  empty=false;revision='4'
  await (window as unknown as {__UIPILOT_PANEL_HISTORY_CHANGED__(): Promise<void>}).__UIPILOT_PANEL_HISTORY_CHANGED__()
  document.querySelector<HTMLButtonElement>('#clear-history')!.click()
  await vi.waitFor(() => expect(ops).toContain('history.clear'))
  await vi.waitFor(() => expect(document.querySelector('.entry-select')).toBeNull())
  window.dispatchEvent(new Event('pagehide'))
})
