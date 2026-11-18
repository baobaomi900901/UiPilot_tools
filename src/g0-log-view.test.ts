// @vitest-environment jsdom
import { afterEach, expect, test } from 'vitest'
import { createG0LogView } from './g0-log-view'

afterEach(() => document.body.replaceChildren())

test('search selects literal matches and navigates with Enter and Shift+Enter', () => {
  const view = createG0LogView()
  document.body.append(view.search, view.previous, view.next, view.count, view.text)
  view.setText('🟢 publication[x]\nPUBLICATION[x]\npublication')
  view.search.focus()
  view.search.value = 'publication[x]'
  view.search.dispatchEvent(new Event('input'))
  expect(view.count.value).toBe('匹配 1 / 2')
  expect(view.text.selectionStart).toBe('🟢 '.length)
  expect(view.text.value.slice(view.text.selectionStart, view.text.selectionEnd)).toBe('publication[x]')

  view.search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }))
  expect(view.count.value).toBe('匹配 2 / 2')
  expect(view.text.value.slice(view.text.selectionStart, view.text.selectionEnd)).toBe('PUBLICATION[x]')
  view.next.click()
  expect(view.count.value).toBe('匹配 1 / 2')
  view.search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true }))
  expect(view.count.value).toBe('匹配 2 / 2')
  expect(document.activeElement).toBe(view.search)
})

test('appending logs preserves the current match and clearing resets the count', () => {
  const view = createG0LogView()
  view.setText('AX_directory\nAX_directory')
  view.search.value = 'AX_directory'
  view.search.dispatchEvent(new Event('input'))
  view.next.click()
  view.text.scrollTop = 18

  view.setText('AX_directory\nAX_directory\nAX_directory')
  expect(view.count.value).toBe('匹配 2 / 3')
  expect(view.text.scrollTop).toBe(18)
  expect(view.text.readOnly).toBe(true)

  view.setText('', true)
  expect(view.count.value).toBe('匹配 0 / 0')
  expect(view.search.value).toBe('AX_directory')
  expect(view.previous.disabled).toBe(true)
  expect(view.next.disabled).toBe(true)
})
