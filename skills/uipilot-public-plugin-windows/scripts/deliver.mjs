// Node 20+. Static checks only. The official CLI owns validation and archive creation.
import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const bundled = new URL('../assets/sdk/', import.meta.url)
const root = existsSync(bundled) ? bundled : new URL('../../../', import.meta.url)
const cli = fileURLToPath(new URL('packages/plugin-cli/dist/cli.mjs', root))

function run(...args) {
  const result = spawnSync(process.execPath, [cli, ...args, '--platform', 'windows', '--json'], {
    encoding: 'utf8', windowsHide: true, stdio: ['ignore', 'pipe', 'inherit'],
  })
  if (result.error) throw result.error
  if (result.status !== 0) {
    process.stderr.write(result.stdout)
    process.exit(result.status ?? 2)
  }
  return JSON.parse(result.stdout)
}

function main(args) {
  if (args.length < 1 || args.length > 2) {
    throw new Error('node deliver.mjs <package-directory> [<new-file.uipilot-plugin>]')
  }
  if (!existsSync(cli)) {
    throw new Error('找不到官方 CLI。请使用完整的 Windows 技能包，或在 UiPilot 仓库运行 npm.cmd run build --workspace @uipilot/plugin-cli')
  }
  const source = resolve(args[0])
  const check = run('validate', source)
  if (args.length === 1) return check

  const file = resolve(args[1])
  const pack = run('pack', source, '--output', file)
  const archive = run('validate', file)
  const sha256 = createHash('sha256').update(readFileSync(file)).digest('hex')
  if (sha256 !== pack.output.sha256.toLowerCase() ||
      archive.plugin.pluginId !== check.plugin.pluginId || archive.plugin.version !== check.plugin.version) {
    throw new Error('归档校验与打包结果不一致。请保留现场并检查打包期间的文件变化。')
  }
  return { source: check.source, target: archive.target, plugin: archive.plugin,
    archive: archive.source, sha256, warnings: pack.warnings ?? [] }
}

try {
  console.log(JSON.stringify(main(process.argv.slice(2)), null, 2))
} catch (error) {
  console.error(error.message)
  process.exitCode = 2
}
