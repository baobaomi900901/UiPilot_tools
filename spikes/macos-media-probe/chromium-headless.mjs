// Explicit local-only experiment. No CDP port, navigation arguments or host device access.
import { execFileSync, spawn } from 'node:child_process'
import { mkdtemp, rm, mkdir } from 'node:fs/promises'
import { join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

const app = '/Applications/Google Chrome.app'
const exe = app + '/Contents/MacOS/Google Chrome'
execFileSync('/usr/bin/codesign', ['--verify', '--deep', '--test-requirement',
  '=identifier "com.google.Chrome" and anchor apple generic and certificate leaf[subject.OU] = "EQHXZ8M8AV"', app])
execFileSync('/usr/bin/lipo', [exe, '-verify_arch', 'arm64'])
if (process.arch !== 'arm64') throw Error('arm64 Node required')

function protocol(child) {
  let sequence = 0, incoming = ''
  const pending = new Map(), crashes = new Set()
  child.stdio[4].setEncoding('utf8').on('data', chunk => {
    incoming += chunk
    let end
    while ((end = incoming.indexOf('\0')) !== -1) {
      const message = JSON.parse(incoming.slice(0, end))
      incoming = incoming.slice(end + 1)
      if (message.method === 'Target.targetCrashed') crashes.add(message.params.targetId)
      const call = pending.get(message.id)
      if (call) {
        pending.delete(message.id)
        clearTimeout(call.timer)
        if (message.error) call.reject(Error(call.method + ' rejected'))
        else call.resolve(message.result)
      }
    }
  })
  function send(method, params = {}, sessionId) {
    return new Promise((resolve, reject) => {
      const id = ++sequence
      const timer = setTimeout(() => { pending.delete(id); reject(Error(method + ' timed out')) }, 8000)
      pending.set(id, { method, resolve, reject, timer })
      child.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + '\0')
    })
  }
  return { send, crashes }
}

// Silent 1 s PCM WAV, looped. The oscillator is separately zero-gained.
async function sampleMedia() {
  const wav = new Uint8Array(44 + 16000), v = new DataView(wav.buffer)
  const tag = (at, s) => wav.set([...s].map(c => c.charCodeAt(0)), at)
  tag(0,'RIFF'); v.setUint32(4,wav.length-8,true); tag(8,'WAVE'); tag(12,'fmt ')
  v.setUint32(16,16,true); v.setUint16(20,1,true); v.setUint16(22,1,true)
  v.setUint32(24,8000,true); v.setUint32(28,16000,true); v.setUint16(32,2,true)
  v.setUint16(34,16,true); tag(36,'data'); v.setUint32(40,16000,true)
  const url = URL.createObjectURL(new Blob([wav], {type:'audio/wav'}))
  const media = document.createElement('audio')
  const context = new AudioContext(), gain = context.createGain(), oscillator = context.createOscillator()
  try {
    media.src = url; media.loop = true
    gain.gain.value = 0
    oscillator.connect(gain).connect(context.destination); oscillator.start()
    await Promise.all([media.play(), context.resume()])
    const firstMedia = media.currentTime, firstAudio = context.currentTime
    window.__mediaActive = true
    await new Promise(resolve => setTimeout(resolve, 200))
    return { mediaPlaying: !media.paused && media.currentTime !== firstMedia,
      audioRunning: context.state === 'running' && context.currentTime > firstAudio,
      speechApi: 'speechSynthesis' in window, utteranceApi: 'SpeechSynthesisUtterance' in window }
  } finally {
    window.__mediaActive = false
    media.pause(); oscillator.stop(); await context.close(); URL.revokeObjectURL(url)
  }
}

async function run(disableSpeech) {
  const tmp = await mkdtemp('/private/tmp/uipilot-headless-')
  let child, exited
  try {
    const profile = join(tmp,'profile')
    await mkdir(profile, {mode:0o700})
    const flags = ['--headless=new','--remote-debugging-pipe','--enable-automation','--disable-audio-output',
      '--disable-audio-input','--use-fake-device-for-media-stream','--deny-permission-prompts',
      '--disable-background-networking','--disable-component-update','--disable-sync','--disable-extensions',
      '--disable-breakpad','--disable-crash-reporter','--disable-crashpad-for-testing','--no-first-run',
      '--no-default-browser-check','--password-store=basic','--use-mock-keychain',
      '--host-resolver-rules=MAP * ~NOTFOUND','--proxy-server=127.0.0.1:0',
      '--autoplay-policy=no-user-gesture-required', '--user-data-dir='+profile,
      ...(disableSpeech ? ['--disable-blink-features=ScriptedSpeechSynthesis'] : []), 'about:blank']
    child = spawn('/usr/bin/arch', ['-arm64',exe,...flags], {env:{PATH:'/usr/bin:/bin', HOME:tmp,
      CFFIXED_USER_HOME:tmp,TMPDIR:tmp}, detached:true, stdio:['ignore','ignore','ignore','pipe','pipe']})
    exited = new Promise(resolve => child.once('exit',resolve))
    const {send, crashes} = protocol(child)
    const {arguments:actual} = await send('Browser.getBrowserCommandLine')
    if (!actual.includes('--disable-audio-output') || !actual.includes('--user-data-dir='+profile)) throw Error('launch flags')
    const {product} = await send('Browser.getVersion')
    const {targetId:logTarget} = await send('Target.createTarget',{url:'chrome://media-internals/'})
    const {sessionId:logSession} = await send('Target.attachToTarget',{targetId:logTarget,flatten:true})
    await send('Runtime.evaluate',{expression:`new Promise(done => {
      const inspect = () => {
        if (document.readyState !== 'complete' || location.protocol !== 'chrome:') return setTimeout(inspect,30)
        for (const key of ['onMediaEvent','updateAudioComponent','onReceiveAudioStreamData']) {
          const original = window.media?.[key]
          if (typeof original !== 'function') continue
          window.media[key] = function (...args) {
            // Retain only the presence of the allocation diagnostic from this private browser.
            const inspectValue = value => {
              if (typeof value === 'string' && /AMB::MakeAudioOutputStream[^\\n]{0,500}fake/i.test(value))
                window.__probeSawFake = true
              else if (value && typeof value === 'object') Object.values(value).forEach(inspectValue)
            }
            inspectValue(args)
            return original.apply(this, args)
          }
        }
        done(true)
      }; inspect()
    })`,awaitPromise:true},logSession)
    await send('Target.setDiscoverTargets',{discover:true})
    const rendererIds = async () => (await send('SystemInfo.getProcessInfo')).processInfo
      .filter(p=>p.type==='renderer').map(p=>p.id)
    async function page() {
      const {targetId} = await send('Target.createTarget',{url:'about:blank'})
      const {sessionId} = await send('Target.attachToTarget',{targetId,flatten:true})
      const playback = send('Runtime.evaluate',{
        expression:'('+sampleMedia.toString()+')()',returnByValue:true,awaitPromise:true},sessionId)
      // Reviewer sampling point: use only this browser's SystemInfo process IDs while media is active.
      const active = await send('Runtime.evaluate',{expression:`new Promise(done => {
        const end = performance.now()+2000
        const poll = () => window.__mediaActive || performance.now()>end ? done(!!window.__mediaActive) : setTimeout(poll,10)
        poll()
      })`,awaitPromise:true,returnByValue:true},sessionId)
      if (!active.result.value) throw Error('missing active playback interval')
      const {result,exceptionDetails} = await playback
      const sample = result.value
      if (exceptionDetails || !sample?.mediaPlaying || !sample.audioRunning ||
          sample.speechApi === disableSpeech || sample.utteranceApi === disableSpeech) throw Error('fixture state')
      return {targetId,sessionId,sample}
    }
    const first = await page(), before = await rendererIds()
    // Page.crash deliberately withholds its reply. Match the event to our exact target.
    void send('Page.crash',{},first.sessionId).catch(()=>{})
    for (let i=0;i<100 && !crashes.has(first.targetId);i++) await sleep(35)
    if (!crashes.has(first.targetId)) throw Error('missing target crash')
    const afterCrash = await rendererIds()
    const second = await page(), after = await rendererIds()
    const rendererExited = before.some(id => !after.includes(id))
    const rendererCreated = after.some(id => !afterCrash.includes(id))
    const {result:logs} = await send('Runtime.evaluate',{expression:'window.__probeSawFake === true',
      returnByValue:true},logSession)
    console.log(JSON.stringify({product,disableSpeech,observedFakeAllocation:logs.value,first:first.sample,targetCrashed:true,
      rendererExited,rendererCreated,replacement:second.sample}))
    await send('Browser.close')
  } finally {
    if (child && child.exitCode === null && child.signalCode === null) {
      await Promise.race([exited,sleep(800)])
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
    }
    if (exited) await exited
    // Reap any helpers remaining in our private process group before cleaning the profile.
    if (child?.pid) {
      try { process.kill(-child.pid,'SIGTERM') } catch (error) { if (error.code !== 'ESRCH') throw error }
    }
    await sleep(1000)
    await rm(tmp,{recursive:true,force:true,maxRetries:3})

  }
}
await run(false)
await run(true)
