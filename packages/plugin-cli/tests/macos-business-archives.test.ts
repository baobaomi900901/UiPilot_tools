import { readFile, readdir } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, it } from 'vitest'

import { readArchiveSnapshot } from '../src/archive-reader.js'
import { readDirectorySnapshot } from '../src/directory-reader.js'
import { parseStrictJson } from '../src/strict-json.js'

const repository = fileURLToPath(new URL('../../../', import.meta.url))
const fixtures = join(repository, 'src-tauri/tests/fixtures/launcher-local-qa')

it.each(['clipboard-history', 'pomodoro', 'ocr', 'translate'])(
  'keeps the Mac QA archive for %s in sync with its business package',
  async slug => {
    const id = `com.uipilot.${slug}`
    const source = await readDirectorySnapshot(join(repository, 'examples/public-plugins', id, 'package'))
    const manifest = parseStrictJson(source.files.get('plugin.json')!) as Record<string, unknown>
    expect(manifest.pluginId).toBe(id)
    expect(manifest.supportedPlatforms).toEqual(['windows'])

    const prefix = slug === 'pomodoro' ? slug : id
    const suffix = slug === 'pomodoro' ? 'local-qa' : 'mac-qa'
    const name = `${prefix}-${manifest.version}-${suffix}.uipilot-plugin`
    const matching = (await readdir(fixtures)).filter(file => file.startsWith(prefix + '-') && file.endsWith('.uipilot-plugin'))
    expect(matching).toEqual([name])

    const archive = readArchiveSnapshot(await readFile(join(fixtures, name)))
    expect(archive.directories).toEqual(source.directories)
    expect([...archive.files.keys()]).toEqual([...source.files.keys()])
    expect(parseStrictJson(archive.files.get('plugin.json')!)).toEqual({
      ...manifest,
      supportedPlatforms: ['windows', 'macos'],
    })
    for (const [path, bytes] of source.files) {
      if (path !== 'plugin.json') {
        expect(archive.files.get(path)!.equals(bytes), `${name}: ${path}`).toBe(true)
      }
    }
  },
)

it('enforces the same desktop business contracts for Windows and the explicit signed Mac profile', async () => {
  const { validateManifest } = await import('../src/manifest.js')
  const cases = JSON.parse(await readFile(join(repository, 'docs/plugin-sdk/tests/desktop-business-candidates.json'), 'utf8')) as {
    label: string; source: string; set?: Record<string, unknown>; valid: boolean; ordinaryMac?: boolean
  }[]
  for (const fixture of cases) {
    const path = ['macos-youdao', 'baidu-ocr-mainresult', 'clipboard-history-host-fixture'].includes(fixture.source)
      ? join(repository, 'tests/fixtures/public-plugins', fixture.source, 'plugin.json')
      : join(repository, 'examples/public-plugins/com.uipilot.' + fixture.source, 'package/plugin.json')
    const manifest = JSON.parse(await readFile(path, 'utf8'))
    manifest.supportedPlatforms = ['windows', 'macos']
    for (const [pointer, value] of Object.entries(fixture.set ?? {})) {
      const keys = pointer.slice(1).split('/')
      const field = keys.pop()!
      const parent = keys.reduce((node, key) => node[key], manifest)
      parent[field] = value
    }
    const macOnly = Buffer.from(JSON.stringify({ ...manifest, supportedPlatforms: ['macos'] }))
    expect(validateManifest(macOnly, 'macos', undefined, 'macos-signed').ok, fixture.label).toBe(fixture.valid)
    expect(validateManifest(macOnly, 'windows').ok, fixture.label).toBe(false)
    const bytes = Buffer.from(JSON.stringify(manifest))
    expect(validateManifest(bytes, 'windows').ok, fixture.label).toBe(fixture.valid)
    expect(validateManifest(bytes, 'macos', undefined, 'macos-signed').ok, fixture.label).toBe(fixture.valid)
    expect(validateManifest(bytes, 'macos').ok, fixture.label).toBe(fixture.ordinaryMac ?? fixture.source === 'notes')
  }
})
