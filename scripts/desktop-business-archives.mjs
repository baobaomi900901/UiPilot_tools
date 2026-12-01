import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const [action, directory, platform, ...rest] = process.argv.slice(2);
if (!directory || rest.length || !(action === 'pack' && !platform ||
    action === 'verify' && ['macos', 'windows'].includes(platform))) {
  throw new Error('Usage: desktop-business-archives.mjs pack NEW_DIRECTORY | verify DIRECTORY windows|macos');
}

const root = fileURLToPath(new URL('../', import.meta.url));
const cli = path.join(root, 'packages/plugin-cli/dist/cli.mjs');
const destination = path.resolve(directory);
if (action === 'pack') mkdirSync(destination);
const output = realpathSync(destination);
const names = ['clipboard-history', 'notes', 'ocr', 'pomodoro', 'translate'];
const archives = names.map(name => ({
  filename: name + '.uipilot-plugin',
  source: path.join(root, 'examples/public-plugins', 'com.uipilot.' + name, 'package'),
}));

function pluginCli(...args) {
  execFileSync(process.execPath, [cli, ...args], { stdio: 'inherit' });
}

if (action === 'pack') {
  for (const { filename, source } of archives) {
    pluginCli('pack', source, '--platform', 'windows', '--output', path.join(output, filename));
  }
}

const expected = archives.map(entry => entry.filename);
const actual = readdirSync(output).filter(name => name.endsWith('.uipilot-plugin')).sort();
if (actual.join('\n') !== expected.join('\n')) throw new Error('Business plugin archive set is incomplete or unexpected');

const sums = archives.map(({ filename }) => {
  const bytes = readFileSync(path.join(output, filename));
  return createHash('sha256').update(bytes).digest('hex') + '  ' + filename + '\n';
}).join('');
const sumsFile = path.join(output, 'SHA256SUMS');
if (action === 'pack') {
  // The inventory is complete only after every pack command succeeded.
  writeFileSync(sumsFile, sums, { flag: 'wx' });
} else {
  if (readFileSync(sumsFile, 'utf8') !== sums) throw new Error('Business plugin SHA256SUMS mismatch');
  for (const { filename, source } of archives) {
    const { pluginId, version, supportedPlatforms } = JSON.parse(readFileSync(path.join(source, 'plugin.json'), 'utf8'));
    if (!supportedPlatforms.includes(platform)) {
      if (platform === 'windows' || filename === 'notes.uipilot-plugin') {
        throw new Error(filename + ' is missing expected ' + platform + ' support');
      }
      continue;
    }
    const args = [cli, 'validate', path.join(output, filename), '--platform', platform, '--json'];
    const { plugin } = JSON.parse(execFileSync(process.execPath, args, { encoding: 'utf8' }));
    if (plugin.pluginId !== pluginId || plugin.version !== version) {
      throw new Error(filename + ' does not match the source plugin ID and version');
    }
    console.log(`Verified ${pluginId}@${version} (${platform})`);
  }
}
