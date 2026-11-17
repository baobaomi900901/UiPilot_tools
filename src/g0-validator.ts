import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {G0InputQueue} from './g0-input'
import './ui-theme.css'
import './g0-validator.css'

type Rect = {x:number;y:number;width:number;height:number}
type View = {status?:string;rect?:Rect|null;kind?:string}
const media=matchMedia('(prefers-color-scheme: dark)')
function theme(){document.documentElement.dataset.colorScheme=media.matches?'dark':'light'}
theme();media.addEventListener('change',theme)
const root = document.querySelector<HTMLElement>('#g0')!
const overlay = location.pathname === '/g0-overlay.html'
function node<K extends keyof HTMLElementTagNameMap>(tag:K,text?:string) {const e=document.createElement(tag);if(text)e.textContent=text;return e}
const status = node('p','尚未执行原生测试；g0_pending')
status.setAttribute('role','status')
async function end() {await invoke('g0_end')}
if (!overlay) {
  root.append(node('h1','UiPilot · G0 内部验证'))
  root.append(node('p','g0-candidate-1 · g0_pending · 普通嵌入 CLI · 仅供内部验证'))
  root.append(node('p','先点击「被动握手」，观察实际权限状态和退出结果。此操作不请求授权、不读取目标 AX、不截图。'))
  const toolbar=node('div');toolbar.className='g0-toolbar'
  const passive=node('button','1. 被动握手')
  const begin=node('button','2. 冻结屏幕并显示遮罩')
  const stop=node('button','结束测试')
  const directory=node('button','查看完整 CG 目录')
  const directoryView=node('pre');directoryView.hidden=true;directoryView.setAttribute('aria-label','完整 CG 目录')
  directory.onclick=()=>void invoke('g0_directory').then(v=>{directoryView.textContent=JSON.stringify(v,null,2);directoryView.hidden=false})
  begin.disabled=true;stop.disabled=true;toolbar.append(passive,begin,stop,directory);root.append(toolbar)
  root.append(node('p','遮罩测试仅在你明确点击后开始；无权限时请自行在系统设置中处理。遮罩内移动鼠标探测，拖动自由框选，Esc 结束。TCC 责任主体仍需实际观察，不能仅由 trusted 推断。'))
  const info=node('pre');info.setAttribute('aria-label','构建、嵌入身份与测试事件');root.append(info,directoryView)
  const footer=node('footer');footer.append(status);root.append(footer)
  let pending=false
  async function refresh() {
    try {
      const s=await invoke<Record<string,unknown>>('g0_status')
      passive.disabled=pending||Boolean(s.busy)||Boolean(s.active)
      begin.disabled=pending||Boolean(s.busy)||Boolean(s.active)||!s.handshake
      stop.disabled=!s.busy&&!s.active
      const text=JSON.stringify(s,null,2);if(info.textContent!==text)info.textContent=text
      status.textContent=String((s.view as View)?.status??'g0_pending')
    }catch {status.textContent='无法读取验证器状态。'}
  }
  async function action(command:string) {
    if(pending)return;pending=true;await refresh()
    try{await invoke(command)}catch(e){status.textContent=String(e)}finally{pending=false;await refresh()}
  }
  passive.onclick=()=>void action('g0_passive')
  begin.onclick=()=>void action('g0_begin')
  stop.onclick=()=>void end().then(refresh)
  void refresh();setInterval(()=>void refresh(),400)
} else {
  document.documentElement.classList.add('g0-overlay')
  const image=node('img');image.alt='本次用户操作冻结的屏幕';image.draggable=false
  const selection=node('div');selection.className='g0-selection';selection.hidden=true
  const hud=node('div');hud.className='g0-hud';hud.setAttribute('role','status')
  root.append(image,selection,hud)
  let display:Rect|undefined
  function paint(view:View) {
    hud.textContent=`${view.status??'g0_pending'} · Esc 结束`
    const r=view.rect;selection.hidden=!r||!display
    if(r&&display){selection.style.left=`${r.x-display.x}px`;selection.style.top=`${r.y-display.y}px`;selection.style.width=`${r.width}px`;selection.style.height=`${r.height}px`;selection.dataset.kind=view.kind??'window'}
  }
  const queue=new G0InputQueue(input=>invoke('g0_pointer',{input}),()=>{hud.textContent='输入队列已撤销；请按 Esc 结束并检查状态。'})
  function pointer(e:PointerEvent,event:string) {
    if(!display)return
    const input={x:e.clientX,y:e.clientY,event,timestamp_ms:Date.now()}
    queue.push(input)
  }
  // The bounded queue replaces hover samples; a leading-edge throttle would
  // drop the final point when the cursor stops between throttle intervals.
  root.addEventListener('pointermove',e=>pointer(e,'move'))
  root.addEventListener('pointerdown',e=>{e.preventDefault();if(e.button===0){root.setPointerCapture(e.pointerId);pointer(e,'down')}})
  root.addEventListener('pointerup',e=>{e.preventDefault();if(e.button===0)pointer(e,'up')})
  document.addEventListener('contextmenu',e=>e.preventDefault())
  document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!e.repeat){e.preventDefault();queue.stop();void end()}})
  void listen<View>('g0://view',event=>paint(event.payload))
  void invoke<{display:{bounds:Rect};image:string;view:View}>('g0_overlay_info').then(s=>{
    display=s.display.bounds;paint(s.view)
    image.onload=()=>requestAnimationFrame(()=>requestAnimationFrame(()=>void invoke('g0_overlay_ready',{width:innerWidth,height:innerHeight,dpr:devicePixelRatio}).catch(()=>{hud.textContent='遮罩坐标校验失败；按 Esc 结束。'})))
    image.onerror=()=>{hud.textContent='冻结图加载失败；AX 不会发布。按 Esc 结束。'}
    image.src=s.image
    window.addEventListener('resize',()=>{if(image.complete&&image.naturalWidth)void invoke('g0_overlay_ready',{width:innerWidth,height:innerHeight,dpr:devicePixelRatio}).catch(()=>{})})
  }).catch(()=>{hud.textContent='遮罩初始化失败；按 Esc 结束。'})
}
