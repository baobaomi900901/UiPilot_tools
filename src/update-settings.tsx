import { Button, Checkbox, Modal } from 'antd'
import { useRef, useState } from 'react'
import type { HostCapabilities } from './host-capabilities'
import { launcherScrollbarOptions } from './launcher-scrollbar'
import { OverlayScrollbarsComponent } from 'overlayscrollbars-react'
import type { useUpdates } from './update-client'

type Updates = ReturnType<typeof useUpdates>
interface UpdateProps {
  updates: Updates
  platform?: HostCapabilities['platform']
}

export function UpdateSettings({updates, platform}: UpdateProps) {
  const { state, act, error } = updates
  if (!state) return error ? <div role="status">{error}</div> : null
  const newer = state.newer?.find(item => !item.pluginId)
  return <section className="update-settings" aria-label="软件更新">
    <div className="update-row">
      <strong>UiPilot v{state.currentVersion}</strong>
      <Button size="small" loading={state.busy} onClick={() => void act('check')}>检查更新</Button>
    </div>
    <Checkbox checked={state.automatic}
      onChange={event => void act('automatic', undefined, event.target.checked)}>自动下载主程序和官方插件更新</Checkbox>
    {[state.app, newer].map(app => app && <div className="update-row" key={app.candidateId}>
      <span>{app.status === 'ready' ? '已下载' : app.status === 'downloading' ? '正在下载' :
        app.status === 'failed' ? '下载失败' : '发现新版本'} v{app.version}
        {app.status === 'downloading' && app.progress !== null && ' · ' + app.progress + '%'}
      </span>
      {app.status === 'ready' ? <InstallAction platform={platform} updates={updates} />
        : (app.status === 'available' || app.status === 'failed') &&
          <Button size="small" disabled={state.busy} onClick={() => void act('download', app.candidateId)}>
            {app.status === 'failed' ? '重试下载' : '下载更新'}
          </Button>}
    </div>)}
    {state.appError && <div role="status">主程序{state.appError}</div>}
    {state.pluginError && <div role="status">官方插件{state.pluginError}</div>}
    {(error || state.message) && <div role="status">{error || state.message}</div>}
  </section>
}

function returnUpdateFocus(origin: HTMLElement | null) {
  const input = origin?.closest('.launcher-surface')?.querySelector<HTMLInputElement>('input[role=combobox]')
  return () => requestAnimationFrame(() => {
    // On deferral the notification may have disappeared. Never steal focus
    // from another control chosen while the host was replying.
    if (document.activeElement !== document.body) return
    if (origin?.isConnected && !origin.matches(':disabled')) origin.focus()
    else if (input?.isConnected && !input.disabled) input.focus()
  })
}

function InstallAction({ updates, platform = 'windows', notice = false }: UpdateProps & { notice?: boolean }) {
  const pending = useRef(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const [confirm, setConfirm] = useState('')
  const [installing, setInstalling] = useState(false)
  const { state, act } = updates
  const app = state?.app
  if (!state || !app || app.status !== 'ready') return null
  const respond = async (action: 'install' | 'later') => {
    if (pending.current || confirm !== app.candidateId) return
    pending.current = true
    const restore = returnUpdateFocus(trigger.current)
    if (action === 'install') setInstalling(true)
    else setConfirm('')
    try {
      await act(action, confirm)
    } finally {
      pending.current = false
      setInstalling(false)
      setConfirm('')
      restore()
    }
  }
  return <>
    <Button ref={trigger} type={notice ? 'text' : 'primary'} size="small" disabled={installing}
      onClick={() => setConfirm(app.candidateId)}>
      {notice ? 'v' + app.version + ' 已下载，安装并重启' : '安装并重启'}
    </Button>
    {confirm === app.candidateId && <Modal open centered className="update-confirmation" title={'安装 UiPilot v' + app.version + '？'}
      okText="安装并重启" cancelText="稍后" onCancel={() => void respond('later')} confirmLoading={installing}
      cancelButtonProps={{disabled: installing, autoFocus: true, autoInsertSpace: false}}
      okButtonProps={{onKeyDown: event => {
        if (event.key === 'Enter' && (event.repeat || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229)) event.preventDefault()
      }}}
      closable={!installing} keyboard={!installing} mask={{closable: !installing}}
      onOk={() => void respond('install')}>
      <p>安装后将重新启动 UiPilot。{platform === 'macos' ? 'macOS' : 'Windows'} 可能要求管理员授权。</p>
      {state.busy && <p role="status">安装将中断正在进行的更新检查或下载。</p>}
      {app.notes && <OverlayScrollbarsComponent className="update-notes"
        options={launcherScrollbarOptions}>
        <div role="region" aria-label="版本说明" tabIndex={0}>{app.notes}</div>
      </OverlayScrollbarsComponent>}
    </Modal>}
  </>
}

export function UpdateNotice({updates, platform, open}: UpdateProps & { open: (tab:'general'|'plugins') => void }) {
  const {state, act} = updates
  if (!state) return null
  const app = state.app?.status === 'ready' && !state.app.later ? state.app : null
  const plugins = state.plugins.filter(p => p.status === 'ready' && !p.later)
  if (!app && !plugins.length) return null
  return <span className="update-notice">
    {(updates.error || state.appError || state.pluginError) && <button type="button" onClick={() => open('general')}>查看更新错误</button>}
    {app && <InstallAction platform={platform} key={app.candidateId} updates={updates} notice />}
    {plugins.length > 0 && <button type="button" onClick={() => open('plugins')}>
      {plugins.length} 个插件可更新
    </button>}
    <button type="button" onClick={event => {
      const restore = returnUpdateFocus(event.currentTarget)
      void Promise.all((app ? [app, ...plugins] : plugins).map(item => act('later', item.candidateId))).then(restore)
    }}>稍后</button>
  </span>
}
