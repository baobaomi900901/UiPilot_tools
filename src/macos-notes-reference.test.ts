// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

const dist = 'examples/public-plugins/com.uipilot.notes/package/dist/'
const read = (file:string) => readFileSync(file,'utf8')
const shared = ['src-tauri/src/public_plugins/panel_action_json.js','src/context-actions-ui.js','src/panel-context-actions.js'].map(read).join('\n').replaceAll('export function','function')
const bootstrap = read('src-tauri/macos-plugin-panel/bootstrap.js').replace('/*__PANEL_CONTEXT_ACTIONS__*/',()=>shared)

it('saves a note from the released panel and loads its title on reopening',async()=>{
  const store = new Map<string,unknown>()
  const open = () => {
    const frame=document.createElement('iframe')
    document.body.append(frame)
    const view=frame.contentWindow!, doc=view.document, messages:string[]=[]
    doc.open();doc.write(read(dist+'panel.html'));doc.close()
    for(const dialog of doc.querySelectorAll('dialog')) {
      dialog.showModal=()=>{dialog.open=true}
      dialog.close=()=>{dialog.open=false}
    }
    Object.defineProperty(view,'webkit',{value:{messageHandlers:{uipilotPanel:{postMessage:async(raw:string)=>{
      const payload=raw.slice(2)
      messages.push(payload)
      if(payload==='take') return JSON.stringify({sessionEpoch:'1',requestId:'public-request-0000000000000001',input:'',theme:'light',data:{}})
      if(payload.startsWith('storage\n')){
        const {operation,key,value}=JSON.parse(payload.slice(8))
        if(operation==='set')store.set(key,value)
        return JSON.stringify({data:operation==='get' ? store.get(key)??null : null})
      }
      return 'true'
    }}}}})
    new Function('window','document','return ('+bootstrap+')("x",true)')(view,doc)
    const logic=read(dist+'notes-logic.js').replaceAll('export ','')
    const panel=read(dist+'panel.js').replace(/^import\s*\{[^}]+\}\s*from ['"].*?['"]/,'')
    new Function('window','document',logic+'\n'+panel)(view,doc)
    return {view,doc,messages}
  }
  const first=open()
  await vi.waitFor(()=>expect(first.messages.some(m=>m.startsWith('{"sessionEpoch"'))).toBe(true))
  first.doc.querySelector<HTMLButtonElement>('#new-btn')!.click()
  first.doc.querySelector<HTMLInputElement>('#new-title-input')!.value='示例笔记'
  first.doc.querySelector('#new-form')!.dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}))
  await vi.waitFor(()=>expect(store.get('notes.entries')).toMatchObject([{title:'示例笔记'}]))
  first.view.dispatchEvent(new Event('pagehide'))
  const reopened=open()
  await vi.waitFor(()=>expect(reopened.doc.querySelector('#note-list')?.textContent).toContain('示例笔记'))
})
