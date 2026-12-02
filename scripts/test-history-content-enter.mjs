import { spawn } from 'node:child_process'
import { createServer } from 'node:http'
import { once } from 'node:events'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import assert from 'node:assert/strict'

// Run from any checkout with Node 22 and a Chromium executable.
const executable = process.argv[2] ?? process.env.CHROMIUM_EXECUTABLE
if (!executable) throw Error('Pass the path to Chrome, Edge, or Chromium as the first argument.')
const file = new URL('../src-tauri/src/plugin_panel/content_enter_isolated.js',import.meta.url)
const script = await readFile(file,'utf8')
const server = createServer((_,res)=>{
  res.setHeader('content-type','text/html')
  res.end(`<button id="row">list row</button><input id="field"><script>
    window.behavior='one';
    window.requestPaste=()=>dispatchEvent(new CustomEvent('uipilot-history-content-paste-request',{detail:JSON.stringify({id:'h1',call:1}),cancelable:true}));
    addEventListener('keydown',e=>{
      if(e.key!=='Enter')return;
      if(window.behavior==='nested' && e.isTrusted){
        dispatchEvent(new KeyboardEvent('keydown',{key:'Enter'})); return;
      }
      if(window.behavior==='later'){setTimeout(window.requestPaste,0);return}
      window.requestPaste();window.requestPaste();
    });
  </script>`)
})
server.listen(0,'127.0.0.1'); await once(server,'listening')
const url='http://127.0.0.1:'+server.address().port+'/panel.html'
const temp=await mkdtemp(join(tmpdir(),'uipilot-enter-world-'))
const child=spawn(executable,[
  '--headless=new','--disable-gpu','--no-first-run','--no-default-browser-check','--disable-background-networking',
  '--user-data-dir='+temp,'--remote-debugging-port=0','about:blank'], {stdio:'ignore'})
const delay=ms=>new Promise(r=>setTimeout(r,ms))
let ws
try {
 let port
 for(let i=0;i<200 && !port;i++){await delay(50);try{port=(await readFile(join(temp,'DevToolsActivePort'),'utf8')).split('\n')[0]}catch{}}
 assert(port)
 const pages=await(await fetch('http://127.0.0.1:'+port+'/json/list')).json()
 ws=new WebSocket(pages.find(p=>p.type==='page').webSocketDebuggerUrl)
 await new Promise(r=>ws.onopen=r)
 const pending=new Map, receipts=[]
 let counter=0
 ws.onmessage=({data})=>{const reply=JSON.parse(data)
   if(reply.id){const fn=pending.get(reply.id);pending.delete(reply.id);fn(reply)}
   if(reply.method==='Runtime.bindingCalled'){assert.equal(reply.params.name,'__uiPilotContentEnter');receipts.push(JSON.parse(reply.params.payload))}
 }
 const call=(method,params={})=>new Promise((resolve,reject)=>{const id=++counter;pending.set(id,r=>r.error?reject(r.error):resolve(r.result));ws.send(JSON.stringify({id,method,params}))})
 const evaluate=s=>call('Runtime.evaluate',{expression:s,returnByValue:true}).then(r=>{assert(!r.exceptionDetails);return r.result.value})
 const enter=async(extra={})=>{await call('Page.bringToFront');assert(!await evaluate('document.hidden'));const init={key:'Enter',code:'Enter',windowsVirtualKeyCode:13,nativeVirtualKeyCode:13};await call('Input.dispatchKeyEvent',{type:'keyDown',...init,...extra});await call('Input.dispatchKeyEvent',{type:'keyUp',...init});await delay(30)}
 await call('Runtime.enable');await call('Page.enable');await call('Emulation.setFocusEmulationEnabled',{enabled:true})
 await call('Runtime.addBinding',{name:'__uiPilotContentEnter',executionContextName:'UiPilot installed panel content enter'})
 await call('Page.addScriptToEvaluateOnNewDocument',{worldName:'UiPilot installed panel content enter',source:script.replace('__ALLOWED_URLS__',JSON.stringify([url]))})
 await call('Page.navigate',{url})
 for (let i=0;i<100 && !await evaluate("document.readyState==='complete' && !!document.querySelector('#row')");i++)await delay(20)
 assert.equal(await evaluate('typeof __uiPilotContentEnter'),'undefined')
 await evaluate("row.focus();requestPaste();dispatchEvent(new KeyboardEvent('keydown',{key:'Enter'}));")
 assert.equal(receipts.length,0)
 await enter()
 assert.equal(receipts.length,1);assert.match(receipts[0].token,/^[a-f0-9]{32}$/)
 for(const mode of ['nested','later']){await evaluate('behavior='+JSON.stringify(mode));await enter();assert.equal(receipts.length,1,mode)}
 await evaluate("behavior='one';field.focus()"); await enter();assert.equal(receipts.length,1)
 await evaluate("row.focus()");await enter({autoRepeat:true});await enter({modifiers:2});assert.equal(receipts.length,1)
 await evaluate("dispatchEvent(new CompositionEvent('compositionstart'))"); await enter();assert.equal(receipts.length,1)
 await evaluate("dispatchEvent(new CompositionEvent('compositionend'));row.className='uipilot-context-actions'");await enter();assert.equal(receipts.length,1)
 await evaluate("row.className=''");await call('Page.bringToFront')
 const rawKey={key:'Enter',code:'Enter',windowsVirtualKeyCode:13,nativeVirtualKeyCode:13}
 await call('Input.dispatchKeyEvent',{type:'keyDown',...rawKey});assert.equal(receipts.length,1)
 await delay(600);await call('Input.dispatchKeyEvent',{type:'keyUp',...rawKey});await delay(25);assert.equal(receipts.length,1)
 await enter();assert.equal(receipts.length,2)
 await call('Page.navigate',{url:url+'?different'});await delay(180);await evaluate('row.focus()');await enter();assert.equal(receipts.length,2)
 console.log('Real Chromium isolated-world checks passed: authenticated single and second Enter, closed main-world binding, synthetic/nested/deferred/edited/repeated/modified/composing/menu/other document denied')
} finally {ws?.close();child.kill();await once(child,'exit').catch(()=>{});server.close();await rm(temp,{recursive:true,force:true,maxRetries:3,retryDelay:50})}
