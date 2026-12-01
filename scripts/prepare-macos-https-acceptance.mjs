// Prepare a separate manual acceptance package without changing the Windows reference.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const output = mkdtempSync(join(realpathSync(tmpdir()), 'uipilot-https-acceptance-'))
const source = join(output, 'package')
mkdirSync(source)
const frozen = 'examples/public-plugins/com.uipilot.demo-http/package'
const tar = join(output, 'source.tar')
execFileSync('git', ['archive', '-o', tar, 'bccecb1', frozen], { cwd: root })
execFileSync('tar', ['-xf', tar, '--strip-components=4', '-C', source, frozen])
const manifestPath = join(source, 'plugin.json')
const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'))
manifest.pluginId = 'com.uipilot.qa-macos-https'
manifest.name = 'Mac HTTPS 验收'
manifest.command.defaultName = 'qa-macos-https'
manifest.supportedPlatforms = ['windows', 'macos']
writeFileSync(manifestPath, JSON.stringify(manifest, null, 2))
const cli = join(root, 'packages/plugin-cli')
execFileSync(process.execPath, [join(cli, 'scripts/build.mjs')], { cwd: cli })
const archive = join(output, 'com.uipilot.qa-macos-https.uipilot-plugin')
const result = JSON.parse(execFileSync(process.execPath, [join(cli, 'dist/cli.mjs'), 'pack', source, '--platform', 'windows', '--output', archive, '--json'], { cwd: root }))
const hash = createHash('sha256').update(readFileSync(archive)).digest('hex')
if (!result.created || result.output.sha256 !== hash) throw new Error('Archive hash mismatch')
console.log(JSON.stringify({ archive, sha256: hash, sourceCommit: 'bccecb1', command: '/qa-macos-https', httpsHosts: manifest.network.httpsHosts }, null, 2))
