import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'

const manifest = JSON.parse(await readFile(new URL('../package/plugin.json', import.meta.url), 'utf8'))
const runtime = await import(new URL('../package/' + manifest.runtime.entry, import.meta.url))

test('Enter copies uppercase and the menu also offers the original', async () => {
  assert.equal(manifest.runtime.resultActions, true)
  assert.deepEqual(manifest.permissions, ['clipboard.write'])
  const input = 'Hello  Straße 中文 🌍'
  const reply = await runtime.onCommand({ requestId: 'a', input })
  assert.equal(reply.requestId, 'a')
  const [row] = reply.results
  assert.equal(row.detail, 'HELLO  STRASSE 中文 🌍')
  assert.equal(row.defaultActionId, 'copy-upper')
  assert.deepEqual(row.actions, [
    { id: 'copy-upper', title: '复制大写文本', type: 'copyText', text: row.detail },
    { id: 'copy-original', title: '复制原文', type: 'copyText', text: input },
  ])
  assert.equal('defaultAction' in row, false)
})

test('accepts a full 16 KiB copy without truncation', async () => {
  const input = '🌍'.repeat(4096)
  const { results } = await runtime.onCommand({ requestId: 'b', input })
  assert.equal(results[0].actions[0].text, input)
})

test('invalid text, uppercase expansion and JSON overflow yield no actions', async () => {
  for (const input of ['', 'a\0b', 'a'.repeat(16385), 'ǰ'.repeat(5462), '\u0001'.repeat(5000)]) {
    const reply = await runtime.onCommand({ requestId: 'c', input })
    assert.equal(reply.requestId, 'c')
    assert.deepEqual(reply.results[0].actions, [])
    assert.equal('defaultActionId' in reply.results[0], false)
    assert.ok(Buffer.byteLength(JSON.stringify(reply)) <= 65536)
  }
})

test('no Runtime action can be dispatched', async () => {
  await assert.rejects(runtime.onAction({ actionId: 'unknown' }), /Unsupported action/)
})
