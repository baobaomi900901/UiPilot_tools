// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

it('starts the released Pomodoro page, pauses, and displays host completion',async()=>{
  document.body.innerHTML=readFileSync('examples/public-plugins/com.uipilot.pomodoro/package/dist/window.html','utf8')
  const calls:string[]=[]
  let state={timerRevision:'0',phase:'idle',durationMs:null as number|null,remainingMs:null as number|null}
  const requestId='public-request-0000000000000001'
  const postMessage=async(raw:string)=>{
    const msg=raw.slice(5)
    calls.push(msg)
    if(msg==='take')return JSON.stringify({requestId,input:'',platform:'macos',theme:'dark',instanceNumber:1,invokedAt:'2026-11-24T00:00:00Z',data:{completionMessage:'离线完成'}})
    if(msg.startsWith('storage\n'))return JSON.stringify({data:null})
    if(msg.startsWith('timer\n')){
      const {op}=JSON.parse(msg.slice(6))
      if(op.operation==='start'){expect(op.input).toEqual({durationMs:600000,completionMessage:'离线完成'});state={timerRevision:'1',phase:'running',durationMs:600000,remainingMs:600000}}
      if(op.operation==='stop')state={...state,timerRevision:'2',phase:'paused'}
      return JSON.stringify({data:state})
    }
    return 'true'
  }
  Object.defineProperty(window,'webkit',{configurable:true,value:{messageHandlers:{uipilotWindow:{postMessage}}}})
  const bridge=readFileSync('src-tauri/macos-plugin-panel/window.js','utf8').replace('/*__WINDOW_JSON__*/',()=>readFileSync('src-tauri/src/public_plugins/panel_action_json.js','utf8'))
  new Function('window','document','return ('+bridge+')("test",false,false)')(window,document)
  const path='../examples/public-plugins/com.uipilot.pomodoro/package/dist/window.js'
  await import(path)
  await vi.waitFor(()=>expect(calls).toContain('ack\n'+requestId))
  document.querySelector<HTMLButtonElement>('#start')!.click()
  await vi.waitFor(()=>expect(document.querySelector<HTMLButtonElement>('#pause')!.disabled).toBe(false))
  document.querySelector<HTMLButtonElement>('#pause')!.click()
  await vi.waitFor(()=>expect(document.querySelector('#status')!.textContent).toContain('暂停'))
  state={...state,timerRevision:'3',phase:'fired',remainingMs:0}
  await (window as unknown as {__UIPILOT_WINDOW_TIMER_CHANGED__():Promise<void>}).__UIPILOT_WINDOW_TIMER_CHANGED__()
  expect(document.querySelector('#status')!.textContent).toContain('完成')
  window.dispatchEvent(new Event('pagehide'))
})
