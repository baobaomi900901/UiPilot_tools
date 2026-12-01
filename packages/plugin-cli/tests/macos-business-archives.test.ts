import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, it } from 'vitest'

import { readArchiveSnapshot } from '../src/archive-reader.js'
import { readDirectorySnapshot } from '../src/directory-reader.js'
import { parseStrictJson } from '../src/strict-json.js'

const repository = fileURLToPath(new URL('../../../', import.meta.url))
const fixtures = join(repository, 'src-tauri/tests/fixtures/launcher-local-qa')

const frozen = [
  ['clipboard-history', 'com.uipilot.clipboard-history-1.2.1-mac-qa.uipilot-plugin', '5da883a7470499f3d61d24fe37c450182fb5fc2574e0dea32d1445e89050a465', '1.2.2'],
  ['ocr', 'com.uipilot.ocr-1.1.0-mac-qa.uipilot-plugin', '5ed56783ceacaefaa75e297bd60ccdaa4aa152bec8daec186429e79397deab36', '1.1.1'],
  ['pomodoro', 'pomodoro-1.2.0-local-qa.uipilot-plugin', '189165c904fda7eda558bb77bb40a617a1ddd71f970ad18264aa0e35171cce3c', '1.2.1'],
  ['translate', 'com.uipilot.translate-1.5.0-mac-qa.uipilot-plugin', '77299376f8c3c51b6a1953652eb904773fe5048a482351591da746140fff380f', '1.5.1'],
] as const

it.each(frozen)('preserves the historical %s archive and checks its desktop promotion', async (slug, filename, digest, promotedVersion) => {
  const bytes = await readFile(join(fixtures, filename))
  expect(createHash('sha256').update(bytes).digest('hex')).toBe(digest)
  const previous = readArchiveSnapshot(bytes)
  const current = await readDirectorySnapshot(join(repository, 'examples/public-plugins', 'com.uipilot.' + slug, 'package'))
  const manifest = parseStrictJson(current.files.get('plugin.json')!) as Record<string, unknown>
  expect(manifest.supportedPlatforms).toEqual(['windows', 'macos'])
  // The first dual-platform release keeps its predecessor's exact business payload.
  // Later versions can change their files without altering the retained regression archive.
  if (manifest.version === promotedVersion) {
    expect({ ...parseStrictJson(previous.files.get('plugin.json')!) as object, version: promotedVersion }).toEqual(manifest)
    expect([...previous.files.keys()]).toEqual([...current.files.keys()])
    for (const [name, data] of current.files) {
      if (name !== 'plugin.json') expect(previous.files.get(name)?.equals(data), name).toBe(true)
    }
  }
})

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
