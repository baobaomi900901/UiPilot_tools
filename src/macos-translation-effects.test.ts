// @vitest-environment jsdom
import {cpSync,mkdtempSync,readFileSync,rmSync} from 'node:fs'
import {resolve,relative} from 'node:path'
import {expect,it,onTestFinished,vi} from 'vitest'

it('runs the translator’s explicit copy, local speech and stop buttons against its captured Panel',async()=>{
  let folder=resolve('examples/public-plugins/com.uipilot.translate/package/dist')
  if (process.env.UIPILOT_TEST_TRANSLATE_DIST) {
    const temporary=mkdtempSync(resolve('.uipilot-translate-test-'))
    onTestFinished(()=>rmSync(temporary,{recursive:true,force:true}))
    folder=resolve(temporary,'dist')
    cpSync(process.env.UIPILOT_TEST_TRANSLATE_DIST,folder,{recursive:true})
  }
  const page=new DOMParser().parseFromString(readFileSync(resolve(folder,'panel.html'),'utf8'),'text/html')
  document.body.replaceChildren(...page.body.childNodes)
  const shared=['src-tauri/src/public_plugins/panel_action_json.js','src-tauri/src/panel_image_bridge.js','src/context-actions-ui.js','src/panel-context-actions.js'].map(f=>readFileSync(f,'utf8')).join('\n').replaceAll('export function','function')
  const script=readFileSync('src-tauri/macos-plugin-panel/bootstrap.js','utf8')
    .replace('/*__PANEL_CONTEXT_ACTIONS__*/',()=>shared)
    .replace('/*__PANEL_SPEECH__*/',()=>readFileSync('src-tauri/src/panel_effects.js','utf8'))
  const text='  value🙂\nsecond  '
  const update={sessionEpoch:'5',requestId:'public-request-0000000000000001',input:'',theme:'dark',data:{text,preferences:{sourceLanguage:'en',targetLanguage:'zh-CHS'}}}
  const calls: string[]=[], playbackId='speech-1'
  Object.defineProperty(window,'webkit',{configurable:true,value:{messageHandlers:{uipilotPanel:{postMessage:async (message:string)=>{
    const op=message.slice('sample\n'.length)
    calls.push(op)
    if(op==='take')return JSON.stringify(update)
    if(op.startsWith('speech\n')){
      const {operation,input}=JSON.parse(op.slice('speech\n'.length))
      if(operation==='voices')return JSON.stringify({data:[{id:'test-en',name:'Test',language:'en'}]})
      if(operation==='play')expect(input).toEqual({text,language:'en'})
      if(operation==='stop')expect(input).toEqual({playbackId})
      return JSON.stringify({data:{playbackId,status:operation==='stop'?'stopped':'playing',language:'en'}})
    }
    return 'true'
  }}}}})
  new Function('window','document','return ('+script+')("sample",false,false,false,null,true,false,true,true)')(window,document)
  const entry=relative(resolve('src'),resolve(folder,'panel.js'))
  await import(/* @vite-ignore */ entry)
  const click=(id:string)=>document.querySelector<HTMLButtonElement>('#'+id)!.click()
  await vi.waitFor(()=>expect(document.querySelector<HTMLButtonElement>('#source-speak')!.disabled).toBe(false))
  expect(calls.some(op=>op.includes('"operation":"play"'))).toBe(false)
  click('source-copy')
  await vi.waitFor(()=>expect(calls).toContain('clipboard.write\n'+text))
  click('source-speak')
  await vi.waitFor(()=>expect(calls.some(op=>op.includes('"operation":"play"'))).toBe(true))
  click('source-speak')
  await vi.waitFor(()=>expect(calls.some(op=>op.includes('"operation":"stop"'))).toBe(true))
  window.dispatchEvent(new Event('pagehide'))
})
