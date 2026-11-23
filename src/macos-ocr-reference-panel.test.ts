// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

it('shows and clears the released OCR panel preview through the document-scoped image bridge', async () => {
  const pkg = 'tests/fixtures/public-plugins/macos-ocr/'
  const html = new DOMParser().parseFromString(readFileSync(pkg+'panel.html','utf8'),'text/html')
  document.body.replaceChildren(...html.body.childNodes)
  const shared = ['src-tauri/src/public_plugins/panel_action_json.js','src-tauri/src/panel_image_bridge.js','src/context-actions-ui.js','src/panel-context-actions.js']
    .map(file => readFileSync(file,'utf8')).join('\n').replaceAll('export function','function')
  const script = readFileSync('src-tauri/macos-plugin-panel/bootstrap.js','utf8').replace('/*__PANEL_CONTEXT_ACTIONS__*/', () => shared)
  const update = {sessionEpoch:'12',requestId:'public-request-0000000000000001',input:'',theme:'dark',data:{}}
  const first = {id:'panel-image-12-2',mimeType:'image/png',width:1,height:1,byteLength:512,previewDataUrl:'data:image/png;base64,AQ=='}
  let image: typeof first | null = first, revision = 2
  const ops: string[] = []
  Object.defineProperty(window,'webkit',{configurable:true,value:{messageHandlers:{uipilotPanel:{postMessage:async (message: string) => {
    const op=message.slice('sample\n'.length)
    ops.push(op)
    if (op.startsWith('action\n')) {
      const action = JSON.parse(op.slice('action\n'.length))
      expect(action).toEqual({requestId:update.requestId, imageId:first.id, action:'recognize',payload:{providerId:'baidu'}})
      return JSON.stringify({data:{ok:true,text:'离线识别🙂\n第二行',lines:['离线识别🙂','第二行']}})
    }
    if (op === 'take') return JSON.stringify(update)
    if (op === 'image.take') return JSON.stringify({sessionEpoch:'12',revision:String(revision),image})
    if (op === 'image.clear') { image = null; revision++ }
    return 'true'
  }}}}})
  new Function('window','document','return (' + script + ')("sample",true,false,true,"12",true,true,true)')(window,document)
  const entry = '../tests/fixtures/public-plugins/macos-ocr/panel.js'
  await import(entry)
  const preview = document.querySelector<HTMLImageElement>('#image')!
  await vi.waitFor(() => expect(preview.getAttribute('src')).toBe(first.previewDataUrl))
  await vi.waitFor(() => expect(document.querySelector<HTMLTextAreaElement>('#ocr-text')!.value).toBe('离线识别🙂\n第二行'))
  expect(ops.filter(op => op.startsWith('action\n'))).toHaveLength(1)
  document.querySelector<HTMLButtonElement>('#copy')!.click()
  await vi.waitFor(() => expect(ops.filter(op=>op.startsWith('clipboard.write\n'))).toEqual(['clipboard.write\n离线识别🙂\n第二行']))
  document.dispatchEvent(new KeyboardEvent('keydown',{key:'k',metaKey:true,bubbles:true,cancelable:true}))
  const shareButton = [...document.querySelectorAll<HTMLButtonElement>('.uipilot-context-action')].find(button => button.textContent === '分享')
  expect(shareButton?.getAttribute('aria-disabled')).toBe('false')
  shareButton!.click()
  expect(ops.some(op => op.startsWith('share.choose'))).toBe(false)
  document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}))
  const ack = ops.indexOf(JSON.stringify({sessionEpoch:'12',requestId:update.requestId}))
  expect(ack).toBeGreaterThan(-1)
  expect(ops.indexOf('image.take')).toBeGreaterThan(ack)
  document.querySelector<HTMLButtonElement>('#clear-image')!.click()
  await vi.waitFor(() => expect(preview.hidden).toBe(true))
  expect(ops.filter(op => op === 'image.clear')).toHaveLength(1)
  expect(document.querySelector<HTMLButtonElement>('#copy')!.disabled).toBe(true)
  window.dispatchEvent(new Event('pagehide'))
})
