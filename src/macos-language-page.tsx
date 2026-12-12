import { Button } from 'antd'
import { ArrowLeftRight, ChevronDown, ClipboardCopy, ImagePlus, ScanText, Share, Square, Volume2, X } from 'lucide-react'
import { OverlayScrollbarsComponent } from 'overlayscrollbars-react'
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactNode, type Ref } from 'react'
import { createContextActionsMenu, type ContextAction, type ContextActionGroups, type ContextActionsMenu } from './context-actions-ui.js'
import { isCompositionKey } from './ime-keyboard'
import { launcherScrollbarOptions } from './launcher-scrollbar'
import { clipboardImage, copyLanguageText, languages, readOcrImage, readTranslationLanguages, recognizeImage, rememberTranslationLanguages, serviceError, translateText } from './macos-language-client'
import { isPrimaryShortcut } from './platform-shortcuts'
import { ShareSurface } from './plugin-share'
import { shareTextDisabledReason, type PluginShareView } from './protocol'
import { TranslationPicker } from './macos-translation-picker'
import './macos-language-page.css'

export interface MacLanguagePageProps {
  feature: 'ocr' | 'translate'
  invocationId: string
  initialText: string
  initialImage?: File
  autoTranslate?: boolean
  onShare: (text: string) => void
  share?: PluginShareView
  selectShareReceiver: (pluginId: string, receiverId: string) => void
  endShare: () => void
  onClose: () => void
}

type Feedback = { message: string; error?: boolean }
type HeaderProps = {
  value: string
  label: string
  placeholder?: string
  readOnly?: boolean
  inputRef: Ref<HTMLTextAreaElement>
  change?: (value: string) => void
  startComposition?: () => void
  endComposition?: () => void
}

// Expanding the textarea inside the overlay viewport keeps multi-line paste and
// native caret/selection intact while using the same scrollbar as other panels.
function Editor({ value, label, placeholder, readOnly, inputRef, change, startComposition, endComposition }: HeaderProps) {
  const node = useRef<HTMLTextAreaElement | null>(null)
  useLayoutEffect(() => {
    const input = node.current
    if (!input) return
    function resize() {
      if (!input) return
      input.style.height = '0'
      input.style.height = input.scrollHeight + 'px'
    }
    resize()
    window.addEventListener('resize', resize)
    return () => window.removeEventListener('resize', resize)
  }, [value])
  return <textarea rows={1} dir="auto" aria-label={label} placeholder={placeholder} readOnly={readOnly}
    spellCheck={false} value={value} ref={element => {
      node.current = element
      if (typeof inputRef === 'function') inputRef(element)
      else if (inputRef) inputRef.current = element
    }} onChange={event => change?.(event.target.value)}
    onCompositionStart={startComposition} onCompositionEnd={endComposition} />
}

function Shell({ feature, sharing, header, children, feedback, actions, onClose, onKeyDown, onPaste }: {
  feature: MacLanguagePageProps['feature']
  sharing: boolean
  header: ReactNode
  children: ReactNode
  feedback: Feedback
  actions: (origin: Element | null) => ContextActionGroups
  onClose: () => void
  onKeyDown: (event: KeyboardEvent<HTMLElement>) => void
  onPaste?: (event: ClipboardEvent<HTMLElement>) => void
}) {
  const menu = useRef<ContextActionsMenu>(null)
  const origin = useRef<Element>(null)
  const footer = useRef<HTMLElement>(null)
  const justComposed = useRef(false)
  const compositionTimer = useRef<ReturnType<typeof setTimeout>>(undefined)
  function openMenu() {
    if (sharing) return
    const current = menu.current ??= createContextActionsMenu(document)
    const target = origin.current ?? document.activeElement
    current.open(actions(target), { primaryModifier: 'meta', origin: target, bottom: (footer.current?.offsetHeight || 36) + 4 })
  }
  useEffect(() => () => { menu.current?.close(false); clearTimeout(compositionTimer.current) }, [])
  // A menu action captures the selection and the current result. Dismiss it if those change.
  useLayoutEffect(() => { menu.current?.close() }, [actions])
  return <section className="mac-language-page" inert={sharing} aria-label={feature === 'ocr' ? 'OCR 文字识别' : '翻译'}
    onPaste={sharing ? undefined : onPaste} onCompositionEnd={() => {
      justComposed.current = true
      clearTimeout(compositionTimer.current)
      compositionTimer.current = setTimeout(() => { justComposed.current = false }, 0)
    }} onFocus={event => {
      if (!event.target.closest('.launcher-footer-actions')) origin.current = event.target
    }} onKeyDown={event => {
      if (sharing || isCompositionKey(event.nativeEvent) || justComposed.current) return
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose(); return }
      if (isPrimaryShortcut(event.nativeEvent, 'k', 'macos')) {
        event.preventDefault(); event.stopPropagation(); if (!event.repeat) openMenu(); return
      }
      onKeyDown(event)
    }}>
    <div className="panel-input-region"><div className="panel-input-row">
      <div role="group" aria-label={'命令 /' + feature} className="panel-command-tag">
        <span>/{feature}</span>
        <Button type="text" size="small" aria-label={'退出 /' + feature} title="返回启动器" icon={<X size={14} />} onClick={onClose} />
      </div>
      {header}
    </div></div>
    <div className="mac-language-body">{children}</div>
    <footer className="launcher-status-region" ref={footer} data-tauri-drag-region>
      <div className={'status-region' + (feedback.error ? ' is-action-error' : '')} title={feedback.message}
        role="status" aria-live="polite" aria-atomic="true">{feedback.message}</div>
      <div className="launcher-footer-actions launcher-status-actions"><button className="launcher-operations-trigger" type="button" aria-keyshortcuts="Meta+K" onMouseDown={event => event.preventDefault()}
        onClick={openMenu}>操作 <kbd>⌘+K</kbd></button></div>
    </footer>
  </section>
}

function Tool({ title, icon, disabled, click }: { title: string; icon: ReactNode; disabled?: boolean; click: () => void }) {
  return <button type="button" className="mac-language-tool" aria-label={title} title={title} disabled={disabled} onMouseDown={event => event.preventDefault()} onClick={click}>{icon}</button>
}

function useFeedback(invocationId: string, feature: MacLanguagePageProps['feature']) {
  const [feedback, setFeedback] = useState<Feedback>({ message: '' })
  const generation = useRef(0)
  function update(message: string, error = false) {
    generation.current++
    setFeedback({ message, error })
  }
  async function copy(value: string) {
    if (!value) return
    const current = ++generation.current
    try {
      await copyLanguageText(invocationId, feature, value)
      if (current === generation.current) update('已复制')
    } catch (error) {
      if (current === generation.current) update(serviceError(error), true)
    }
  }
  return { feedback, update, copy }
}

function shareAction(text: string, onShare: MacLanguagePageProps['onShare']): ContextAction {
  const disabledReason = shareTextDisabledReason(text)
  return { id: 'host-share', title: '分享', icon: 'arrow', disabledReason, run: () => { if (!disabledReason) onShare(text) } }
}

function OcrPage({ invocationId, initialImage, onClose, onShare, share }: MacLanguagePageProps) {
  const header = useRef<HTMLInputElement>(null)
  const editor = useRef<HTMLTextAreaElement>(null)
  const picker = useRef<HTMLInputElement>(null)
  const sequence = useRef(0)
  const [preview, setPreview] = useState('')
  const [text, setText] = useState('')
  const [busy, setBusy] = useState(false)
  const { feedback, update, copy } = useFeedback(invocationId, 'ocr')

  async function recognize(next?: File) {
    if (!next && (!preview || busy)) return
    const ticket = ++sequence.current
    if (next) {
      header.current?.focus()
      setPreview('')
    }
    setText(''); setBusy(true); update('正在识别图片…')
    try {
      const data = next ? await readOcrImage(next) : preview
      if (ticket !== sequence.current) return
      if (next) setPreview(data)
      const result = await recognizeImage(invocationId, data)
      if (ticket !== sequence.current) return
      setText(result.text)
      update(result.text.trim() ? '识别完成' : '图片中没有识别到文字。')
    } catch (error) {
      if (ticket === sequence.current) update(serviceError(error), true)
    } finally {
      if (ticket === sequence.current) setBusy(false)
    }
  }
  useEffect(() => {
    header.current?.focus()
    if (initialImage) void recognize(initialImage)
    return () => { ++sequence.current }
  }, [invocationId, initialImage])

  const choose = () => picker.current?.click()
  const send = shareAction(text, onShare)
  const recognizeAction: ContextAction = { id: 'ocr-recognize', title: '识别图片', shortcut: 'Enter', icon: 'search',
    disabledReason: busy ? '正在识别' : !preview ? '请先粘贴或选择图片' : undefined, run: () => recognize() }
  const resultActions: ContextAction[] = [
    { id: 'ocr-copy', title: '复制识别结果', icon: 'copy', disabledReason: !text ? '还没有识别结果' : undefined, run: () => copy(text) },
    send,
  ]
  return <Shell feature="ocr" sharing={!!share} feedback={feedback.message ? feedback : { message: '百度 OCR' }} onClose={onClose}
    header={<label className="mac-ocr-command">
      {preview && <span className="launcher-image-input"><img src={preview} alt="待识别图片缩略图" draggable={false} /></span>}
      <input ref={header} aria-label="待识别图片" autoComplete="off" spellCheck={false}
        placeholder={preview || busy ? '' : '粘贴图片，或选择本机图片'}
        onBeforeInput={event => event.preventDefault()} onInput={event => { event.currentTarget.value = '' }} />
    </label>}
    actions={origin => ({
      context: origin === editor.current ? resultActions : [recognizeAction],
      global: [{ id: 'ocr-choose', title: '选择图片', icon: 'plus', run: choose }, ...(origin === editor.current ? [recognizeAction] : resultActions)],
    })}
    onKeyDown={event => {
      if (event.target !== header.current) return
      if (event.key === 'Backspace') {
        event.preventDefault()
        if (event.repeat) return
        if (!preview && !busy) { onClose(); return }
        ++sequence.current
        setPreview(''); setText(''); setBusy(false); update('')
      }
      if (event.key === 'Enter') {
        event.preventDefault()
        if (!event.repeat && !busy) { if (preview) void recognize(); else choose() }
      }
    }}
    onPaste={event => {
      const next = clipboardImage(event.clipboardData)
      if (!next && event.target !== header.current) return
      event.preventDefault()
      event.stopPropagation()
      if (next) void recognize(next)
    }}>
    <input type="file" accept="image/png,image/jpeg,image/bmp,image/x-ms-bmp,.bmp" ref={picker} hidden onChange={event => {
      const next = event.target.files?.[0]
      event.target.value = ''
      if (next) void recognize(next)
    }} />
    <div className="mac-language-ocr">
      <section className="mac-language-pane" aria-label="待识别图片预览">
        <div className="mac-language-toolbar"><span>图片</span>
          <Tool title={preview ? '更换图片' : '选择图片'} icon={<ImagePlus />} click={choose} />
          <Tool title="重新识别" icon={<ScanText />} disabled={busy || !preview} click={() => void recognize()} />
        </div>
        <div className="mac-language-preview">{preview
          ? <img alt="待识别图片" src={preview} />
          : <button type="button" className="mac-language-choose" onClick={choose}><ImagePlus size={24} />选择图片</button>}</div>
      </section>
      <section className="mac-language-pane" aria-label="识别结果">
        <div className="mac-language-toolbar"><span>识别结果</span>
          <Tool title="复制识别结果" icon={<ClipboardCopy />} disabled={!text} click={() => void copy(text)} />
          <Tool title="分享识别结果" icon={<Share />} disabled={!!send.disabledReason} click={send.run} />
        </div>
        <OverlayScrollbarsComponent className="mac-language-scroll" options={launcherScrollbarOptions}>
          <Editor label="编辑识别结果" inputRef={editor} value={text} readOnly={busy} change={value => { setText(value); update('已编辑') }} />
        </OverlayScrollbarsComponent>
      </section>
    </div>
  </Shell>
}

type PickerTrigger = 'source' | 'target' | 'provider' | 'detected'
const languageNames = new Map(languages.map(language => [language.id, language.label]))
languageNames.set('auto', '自动检测')

function useSpeech(failed: () => void) {
  const current = useRef<SpeechSynthesisUtterance>(null)
  const [playing, setPlaying] = useState<'source' | 'result'>()
  const stop = useCallback(() => {
    if (current.current) {
      current.current.onend = current.current.onerror = null
      current.current = null
      window.speechSynthesis?.cancel()
    }
    setPlaying(undefined)
  }, [])
  useEffect(() => stop, [stop])
  function speak(side: 'source' | 'result', text: string, language: string) {
    const toggle = playing === side
    stop()
    if (toggle || !text) return
    try {
      const speech = window.speechSynthesis
      const utterance = new SpeechSynthesisUtterance(text)
      utterance.lang = ({ 'zh-CHS': 'zh-CN', 'zh-CHT': 'zh-TW' } as Record<string, string>)[language] ?? language
      const voices = speech.getVoices().filter(voice => voice.localService)
      const lang = utterance.lang.toLowerCase()
      const voice = voices.find(voice => voice.lang.toLowerCase() === lang)
        ?? voices.find(voice => voice.lang.split('-')[0].toLowerCase() === lang.split('-')[0])
      if (!voice) { failed(); return }
      utterance.voice = voice
      current.current = utterance
      utterance.onend = () => { if (current.current === utterance) { current.current = null; setPlaying(undefined) } }
      utterance.onerror = () => { if (current.current === utterance) { current.current = null; setPlaying(undefined); failed() } }
      setPlaying(side)
      speech.speak(utterance)
    } catch { stop(); failed() }
  }
  return { stop, playing, speak }
}

function TranslatePage({ invocationId, initialText, autoTranslate, onClose, onShare, share }: MacLanguagePageProps) {
  const header = useRef<HTMLInputElement>(null)
  const editor = useRef<HTMLTextAreaElement>(null)
  const sourceButton = useRef<HTMLButtonElement>(null)
  const opener = useRef<HTMLButtonElement>(null)
  const [activeTrigger, setActiveTrigger] = useState<PickerTrigger>()
  const picker = activeTrigger === 'detected' ? 'source' : activeTrigger
  const [command, setCommand] = useState('')
  const [translationError, setTranslationError] = useState('')
  const resultNode = useRef<HTMLDivElement>(null)
  const sequence = useRef(0)
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined)
  const composing = useRef(false)
  const [source, setSource] = useState(initialText)
  const [{ from, to }, setPair] = useState(readTranslationLanguages)
  const [result, setResult] = useState('')
  const [detected, setDetected] = useState('')
  const [busy, setBusy] = useState(false)
  const { feedback, update, copy } = useFeedback(invocationId, 'translate')
  const speech = useSpeech(() => update('无法朗读，请检查 macOS 中此语言的系统声音。', true))
  const sourceLanguage = from === 'auto' ? detected : from

  function schedule(text: string, origin: string, target: string, delay: number) {
    const ticket = ++sequence.current
    clearTimeout(timer.current)
    speech.stop()
    setResult('')
    setDetected('')
    setBusy(false)
    setTranslationError('')
    update('')
    if (!text.trim() || composing.current) return
    timer.current = setTimeout(async () => {
      if (ticket !== sequence.current) return
      setBusy(true)
      try {
        const translation = await translateText(invocationId, text, origin, target)
        if (ticket !== sequence.current) return
        setResult(translation.text)
        setDetected(translation.sourceLanguage ?? '')
        if (!translation.text) setTranslationError('服务未返回译文。')
      } catch (error) {
        if (ticket === sequence.current) setTranslationError(serviceError(error))
      } finally {
        if (ticket === sequence.current) setBusy(false)
      }
    }, delay)
  }

  useEffect(() => {
    header.current?.focus()
    window.speechSynthesis?.getVoices()
    setSource(initialText)
    setCommand('')
    if (autoTranslate && initialText.trim()) schedule(initialText, from, to, 0)
    return () => { ++sequence.current; clearTimeout(timer.current) }
  }, [invocationId, initialText, autoTranslate])

  function changeLanguages(origin: string, target: string, text = source) {
    setPair({ from: origin, to: target })
    rememberTranslationLanguages(origin, target)
    schedule(text, origin, target, 0)
  }
  const swappable = Boolean(result && sourceLanguage !== 'auto' && languageNames.has(sourceLanguage))
  function swap() {
    if (!swappable) return
    setSource(result)
    changeLanguages(to, sourceLanguage, result)
  }
  function submitCommand() {
    if (!command.trim()) return
    setSource(command)
    schedule(command, from, to, 0)
  }
  const submit = () => schedule(source, from, to, 0)
  function choose(id: string) {
    if (picker === 'source' && id !== from) changeLanguages(id, to)
    if (picker === 'target' && id !== to) changeLanguages(from, id)
    setActiveTrigger(undefined)
  }
  useLayoutEffect(() => {
    if (picker || !opener.current) return
    const origin = opener.current.isConnected ? opener.current : sourceButton.current
    opener.current = null
    origin?.focus()
  }, [picker])
  function trigger(kind: PickerTrigger, label: string, text: string) {
    const detectedButton = kind === 'detected'
    return <button type="button" ref={kind === 'source' ? sourceButton : undefined}
      className={detectedButton ? 'mac-translation-detected' : kind === 'provider' ? 'mac-translation-provider' : 'mac-translation-language'}
      aria-label={label} aria-haspopup="dialog" aria-expanded={activeTrigger === kind}
      onClick={event => { opener.current = event.currentTarget; setActiveTrigger(kind) }}>
      <span>{text}</span>{!detectedButton && <ChevronDown size={16} aria-hidden />}
    </button>
  }
  const detectedName = languageNames.get(detected)
  const detection = detectedName ? '识别为 ' + detectedName : result ? '未识别' : '等待识别'
  const playSource = () => speech.speak('source', source, sourceLanguage)
  const playResult = () => speech.speak('result', result, to)
  const send = shareAction(result, onShare)
  function actions(origin: Element | null): ContextActionGroups {
    const inResult = Boolean(origin?.closest('.mac-language-translation-result'))
    const inCommand = origin === header.current
    const side = inResult ? '译文' : '原文'
    return {
      context: [
        ...(!inResult ? [{ id: 'translate-submit', title: '翻译原文', icon: 'arrow' as const, shortcut: inCommand ? 'Enter' : '⌘+Enter',
          disabledReason: !(inCommand ? command : source).trim() ? '请输入原文' : undefined, run: inCommand ? submitCommand : submit }] : []),
        { id: 'translate-copy', title: '复制' + side, icon: 'copy', disabledReason: !(inResult ? result : source) ? '没有可用文本' : undefined,
          run: () => copy(inResult ? result : source) },
        { id: 'translate-speak', title: speech.playing === (inResult ? 'result' : 'source') ? '停止朗读' : '朗读' + side,
          disabledReason: !(inResult ? result : source.trim() && sourceLanguage) ? '等待文本和语言' : undefined, run: inResult ? playResult : playSource },
        ...(inResult ? [send] : []),
      ],
      global: [
        ...(inResult ? [] : [send]),
        { id: 'translate-swap', title: '交换语言与文本', icon: 'arrow', disabledReason: !swappable ? '需要已识别语言的译文' : undefined, run: swap },
        { id: 'translate-focus', title: '编辑原文', icon: 'edit', shortcut: '⌘+F', run: () => editor.current?.focus() },
      ],
    }
  }
  return <Shell feature="translate" sharing={!!share} onClose={onClose} actions={actions} feedback={feedback}
    header={<input ref={header} className="mac-translation-command" aria-label="翻译命令输入" placeholder="输入原文后回车"
      spellCheck={false} autoComplete="off" value={command} onChange={event => setCommand(event.target.value)} />}
    onKeyDown={event => {
      if (isPrimaryShortcut(event.nativeEvent, 'f', 'macos')) { event.preventDefault(); editor.current?.focus(); return }
      if (event.target === header.current) {
        if (event.key === 'Backspace' && !command) { event.preventDefault(); onClose() }
        if (event.key === 'Enter') {
          event.preventDefault()
          if (!event.repeat) submitCommand()
        }
        if (event.key === 'ArrowDown') { event.preventDefault(); editor.current?.focus() }
        return
      }
      if (event.target !== editor.current || composing.current) return
      if (isPrimaryShortcut(event.nativeEvent, 'Enter', 'macos')) {
        event.preventDefault()
        if (!event.repeat) submit()
      }
      if (event.key === 'ArrowDown' && event.metaKey && result) { event.preventDefault(); resultNode.current?.focus() }
    }}>
    <div className="mac-language-translate">
      <section className="mac-translation-column" aria-label="原文">
        {trigger('source', '源语言', languageNames.get(from)!)}
        <OverlayScrollbarsComponent className="mac-language-scroll" options={launcherScrollbarOptions}>
          <Editor label="翻译原文" inputRef={editor} value={source} placeholder="输入要翻译的文本"
            change={value => { setSource(value); schedule(value, from, to, 500) }}
            startComposition={() => { composing.current = true; schedule(source, from, to, 0) }}
            endComposition={() => { composing.current = false; schedule(editor.current?.value ?? source, from, to, 500) }} />
        </OverlayScrollbarsComponent>
        <div className="mac-translation-tools">
          <Tool title={speech.playing === 'source' ? '停止朗读原文' : '朗读原文'} icon={speech.playing === 'source' ? <Square /> : <Volume2 />}
            disabled={!source.trim() || !sourceLanguage} click={playSource} />
          <Tool title="复制原文" icon={<ClipboardCopy />} disabled={!source} click={() => void copy(source)} />
          {from === 'auto' && trigger('detected', detection, detection)}
        </div>
      </section>
      <Tool title="交换语言与文本" icon={<ArrowLeftRight />} disabled={!swappable} click={swap} />
      <section className="mac-translation-column mac-language-translation-result" aria-label="翻译结果">
        {trigger('target', '目标语言', languageNames.get(to)!)}
        <OverlayScrollbarsComponent className="mac-language-scroll" options={launcherScrollbarOptions}>
          <div ref={resultNode} role="region" aria-label="译文" aria-busy={busy} tabIndex={0} className="mac-language-result" dir="auto">{result}</div>
          {!result && <p role="status" className="mac-translation-status" data-error={Boolean(translationError)}>
            {translationError || (busy ? '正在翻译…' : '译文将显示在这里')}
          </p>}
        </OverlayScrollbarsComponent>
        <div className="mac-translation-tools">
          <Tool title={speech.playing === 'result' ? '停止朗读译文' : '朗读译文'} icon={speech.playing === 'result' ? <Square /> : <Volume2 />}
            disabled={!result} click={playResult} />
          <Tool title="复制译文" icon={<ClipboardCopy />} disabled={!result} click={() => void copy(result)} />
          <Tool title="分享译文" icon={<Share />} disabled={!!send.disabledReason} click={send.run} />
          {trigger('provider', '翻译源', '有道翻译')}
        </div>
      </section>
    </div>
    {picker && <TranslationPicker kind={picker} value={picker === 'source' ? from : picker === 'target' ? to : 'youdao'}
      onSelect={choose} onClose={() => setActiveTrigger(undefined)} />}
  </Shell>
}

export function MacLanguagePage(props: MacLanguagePageProps) {
  const restoreFocus = useRef<() => void>(null)
  function beginShare(text: string) {
    if (props.share) return
    const origin = document.activeElement
    if (origin instanceof HTMLElement) {
      const input = origin instanceof HTMLTextAreaElement || origin instanceof HTMLInputElement ? origin : null
      const start = input?.selectionStart
      const end = input?.selectionEnd
      const direction = input?.selectionDirection
      const selection = document.getSelection()
      const range = selection?.rangeCount && !selection.isCollapsed ? selection.getRangeAt(0).cloneRange() : null
      restoreFocus.current = () => {
        if (!origin.isConnected) return
        origin.focus({ preventScroll: true })
        if (start != null && end != null) input?.setSelectionRange(start, end, direction ?? 'none')
        else if (range && origin.contains(range.commonAncestorContainer)) {
          selection?.removeAllRanges()
          selection?.addRange(range)
        }
      }
    }
    props.onShare(text)
  }
  useLayoutEffect(() => {
    if (!props.share) {
      restoreFocus.current?.()
      restoreFocus.current = null
    }
  }, [props.share])
  const Page = props.feature === 'ocr' ? OcrPage : TranslatePage
  return <>
    <Page key={props.invocationId} {...props} onShare={beginShare} />
    {props.share && <ShareSurface macos share={props.share} select={props.selectShareReceiver} close={props.endShare} />}
  </>
}
