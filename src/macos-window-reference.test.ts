// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

function start(name:string, data:unknown, file:unknown = null) {
  const frame=document.createElement('iframe')
  document.body.append(frame)
  const view=frame.contentWindow!
  const doc=view.document
  doc.open();doc.write(readFileSync('tests/fixtures/public-plugins/macos-window/'+name+'/window.html','utf8'));doc.close()
  const messages:string[]=[]
  const update={requestId:'public-request-0000000000000001',input:'演示',platform:'macos',theme:'light',instanceNumber:1,invokedAt:'2026-11-24T00:00:00Z',data}
  Object.defineProperty(view,'webkit',{value:{messageHandlers:{uipilotWindow:{postMessage: async (raw:string)=>{
    const msg=raw.slice('test\n'.length);messages.push(msg)
    if(msg==='take')return JSON.stringify(update)
    if(msg.startsWith('file\n'))return JSON.stringify({data:file})
    return 'true'
  }}}}})
  const bridge=readFileSync('src-tauri/macos-plugin-panel/window.js','utf8').replace('/*__WINDOW_JSON__*/',()=>readFileSync('src-tauri/src/public_plugins/panel_action_json.js','utf8'))
  new Function('window','document','return ('+bridge+')("test",'+(name==='json-workbench')+',false)')(view,doc)
  new Function('window','document',readFileSync('examples/public-plugins/com.uipilot.'+name+'/package/dist/window.js','utf8'))(view,doc)
  return {doc,messages,update,view}
}

it('initializes the released demo-window DOM with actual Window fields',async()=>{
  const {doc,messages,update}=start('demo-win',{returnText:'结果'})
  await vi.waitFor(()=>expect(messages).toContain('ack\n'+update.requestId))
  expect(['input','platform','theme','instance','return-text'].map(id=>doc.getElementById(id)!.textContent)).toEqual(['演示','macos','light','1','结果'])
})
it.each([true,false])('lets the released workbench explicitly import or cancel without exposing a path (%s)',async select=>{
  const value=select?{name:'sample.txt',text:'  文字🙂\n',byteLength:13}:null
  const {doc,messages,update}=start('json-workbench',{ok:true,revision:0,text:'',hasSaved:false},value)
  await vi.waitFor(()=>expect(messages).toContain('ack\n'+update.requestId))
  expect(messages.some(m=>m.startsWith('file'))).toBe(false)
  doc.querySelector<HTMLButtonElement>('#import')!.click()
  await vi.waitFor(()=>expect(messages).toContain('file\n'+update.requestId))
  await vi.waitFor(()=>expect(doc.querySelector<HTMLTextAreaElement>('#input')!.value).toBe(value?.text??''))
})
