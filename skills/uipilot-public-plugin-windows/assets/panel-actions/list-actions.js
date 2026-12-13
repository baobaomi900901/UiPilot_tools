// Windows Host 0.18+. The listbox itself owns focus (aria-activedescendant).
// read() returns { sessionEpoch, revision, modal, selected: { id, text } | null }.
// Increment revision on selection, query, data or session replacement.
export function bindListActions(panel, list, { read, move, open }) {
  let disposed = false
  let copying = false

  // Manifest hostKeys: ["ArrowDown", "ArrowUp"]. Leave search Enter with the host.
  function navigate(key) {
    if (key === 'ArrowDown') move(1)
    if (key === 'ArrowUp') move(-1)
  }
  const offKeys = panel.onHostKey(event => {
    const state = read()
    if (!disposed && !state.modal && state.sessionEpoch === event.sessionEpoch) navigate(event.key)
  })

  function keydown(event) {
    if (event.target !== list || event.defaultPrevented || event.isComposing || event.keyCode === 229 ||
        event.ctrlKey || event.shiftKey || event.metaKey || event.altKey) return
    const { selected, modal } = read()
    if (modal || disposed) return
    if (event.key === 'Enter' && selected) {
      event.preventDefault()
      if (!event.repeat) open(selected.id)
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      navigate(event.key)
    }
  }
  list.addEventListener('keydown', keydown)

  const offMenu = panel.onActions(({ source }) => {
    const { sessionEpoch, revision, modal, selected } = read()
    if (modal) return null
    if (!selected || source !== 'content' || list.ownerDocument.activeElement !== list) return {}
    const { id, text } = selected
    const current = () => {
      if (disposed) return false
      const now = read()
      return !now.modal && now.sessionEpoch === sessionEpoch && now.revision === revision &&
        now.selected?.id === id && now.selected.text === text
    }
    const reason = copying ? '正在复制' : !text ? '内容为空' :
      !panel.clipboard ? '复制功能不可用' : undefined
    return { context: [
      { id: 'open-entry', title: '查看详情', icon: 'eye', shortcut: 'Enter',
        run() { if (current()) return open(id) } },
      { id: 'copy-entry', title: '复制条目', icon: 'copy',
        ...(reason ? { disabledReason: reason } : {}),
        async run() {
          if (reason || copying || !current()) return
          const status = panel.setStatus
          copying = true
          let feedback
          try {
            await panel.clipboard.writeText({ text })
            feedback = { message: '已复制', tone: 'success' }
          } catch (error) {
            if (error?.name === 'ExpiredPanelSession') return
            const message = error?.name === 'PermissionDenied' ? '请在设置中授权写入剪贴板' : '复制失败，请检查内容'
            feedback = { message, tone: 'error' }
          } finally {
            copying = false
          }
          if (current()) await status(feedback)
        } },
    ] }
  })

  // Call only on teardown. Unsubscribing Host Keys terminates the panel session.
  return () => {
    disposed = true
    list.removeEventListener('keydown', keydown)
    offMenu()
    offKeys()
  }
}
