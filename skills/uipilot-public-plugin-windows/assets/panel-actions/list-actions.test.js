import assert from 'node:assert/strict'
import test from 'node:test'
import { bindListActions } from './list-actions.js'

function fixture() {
  const state = { sessionEpoch: '1', revision: 1, selected: { id: 'a', text: '缓存' } }
  const events = {}
  const writes = [], statuses = [], opened = []
  const subscribe = key => fn => {
    assert.equal(events[key], undefined)
    events[key] = fn
    return () => { delete events[key] }
  }
  const panel = {
    onHostKey: subscribe('host'), onActions: subscribe('menu'),
    clipboard: { async writeText(value) { writes.push(value) } },
    async setStatus(value) { statuses.push(value) },
  }
  const list = {
    ownerDocument: {},
    addEventListener(key, fn) { subscribe(key)(fn) },
    removeEventListener(key) { delete events[key] },
  }
  const dispose = bindListActions(panel, list, {
    read: () => state,
    move(direction) {
      state.selected = direction > 0 ? { id: 'b', text: '索引' } : { id: 'a', text: '缓存' }
      state.revision++
      list.ownerDocument.activeElement = list
    },
    open(id) { opened.push(id) },
  })
  return { panel, state, list, events, writes, statuses, opened, dispose,
    menu: () => events.menu({ source: 'content' }),
    down: () => events.host({ key: 'ArrowDown', sessionEpoch: '1' }),
  }
}

test('Host input and focused list offer different actions. Enter and menu open the same row', async () => {
  const f = fixture()
  assert.deepEqual(f.menu(), {})
  f.down()
  assert.deepEqual(f.events.menu({ source: 'hostInput' }), {})
  const [open, copy] = f.menu().context
  const enter = { target: f.list, key: 'Enter', preventDefault() {} }
  f.events.keydown({ ...enter, isComposing: true })
  f.events.keydown({ ...enter, repeat: true })
  f.events.keydown({ ...enter, target: {} })
  assert.deepEqual(f.opened, [])
  f.events.keydown(enter)
  open.run()
  assert.deepEqual(f.opened, ['b', 'b'])
  await copy.run()
  assert.deepEqual(f.writes, [{ text: '索引' }])
  assert.deepEqual(f.statuses, [{ message: '已复制', tone: 'success' }])
  f.state.modal = true
  assert.equal(f.menu(), null)
})

test('no writes or navigation after selection, query, session or document changes', async () => {
  const f = fixture()
  f.down()
  for (const change of [
    () => { f.state.selected = { id: 'a', text: '缓存' } },
    () => { f.state.revision++ },
    () => { f.state.sessionEpoch = '2' },
    f.dispose,
  ]) {
    const [open, copy] = f.menu().context
    change()
    open.run()
    await copy.run()
  }
  assert.deepEqual(f.opened, [])
  assert.deepEqual(f.writes, [])
  assert.deepEqual(f.events, {})
})

test('denial is explained without exposing an exception or retrying', async () => {
  const f = fixture()
  f.down()
  f.panel.clipboard.writeText = async value => {
    f.writes.push(value)
    throw Object.assign(new Error('private'), { name: 'PermissionDenied' })
  }
  await f.menu().context[1].run()
  assert.equal(f.writes.length, 1)
  assert.deepEqual(f.statuses, [{ message: '请在设置中授权写入剪贴板', tone: 'error' }])
})

test('a pending copy disables duplicates and late feedback cannot overwrite a new row', async () => {
  const f = fixture()
  f.down()
  let finish
  f.panel.clipboard.writeText = value => new Promise(resolve => {
    f.writes.push(value)
    finish = resolve
  })
  const copy = f.menu().context[1]
  const pending = copy.run()
  assert.ok(f.menu().context[1].disabledReason)
  await copy.run()
  f.events.keydown({ target: f.list, key: 'ArrowUp', preventDefault() {} })
  finish()
  await pending
  assert.deepEqual(f.writes, [{ text: '索引' }])
  assert.deepEqual(f.statuses, [])
  assert.equal(f.menu().context[1].disabledReason, undefined)
})
