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
