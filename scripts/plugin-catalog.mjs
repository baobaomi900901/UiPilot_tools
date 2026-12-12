import { createPublicKey, sign, verify } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const allowed = JSON.parse(readFileSync(new URL('./official-plugins.json', import.meta.url)));
const keyId = 'official-v1';
const tag = /^plugins-[0-9]{8}-[0-9]{2,}$/;

function requireValid(value, field) {
  if (!value) throw new Error('Invalid official plugin catalog: ' + field);
}

// JSON.parse silently discards duplicate keys. Match all complete string tokens,
// then compare the number followed by ':' with the surviving object members.
function strictJson(text) {
  let count = 0;
  const result = JSON.parse(text, (_, value) => {
    if (value && typeof value === 'object' && !Array.isArray(value)) count += Object.keys(value).length;
    return value;
  });
  for (const token of text.matchAll(/"(?:[^"\\]|\\.)*"\s*(:?)/gu)) {
    if (token[1]) count--;
  }
  requireValid(count === 0, 'duplicate fields');
  return result;
}

function fields(value, expected) {
  requireValid(Object.keys(value).sort().join(' ') === expected.split(' ').sort().join(' '), expected);
}

function decode(value, length) {
  const bytes = Buffer.from(value, 'base64');
  requireValid(bytes.toString('base64') === value && (!length || bytes.length === length), 'base64');
  return bytes;
}

function version(v) {
  requireValid(typeof v === 'string' && /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(v), 'version');
  const numbers = v.split('.').map(Number);
  requireValid(numbers.every(x => x <= 4294967295), 'version');
  return numbers;
}

function newer(a, b) {
  const x = version(a), y = version(b);
  return (x[0] - y[0] || x[1] - y[1] || x[2] - y[2]) > 0;
}

function asset(repo, release, entry) {
  requireValid(/^[A-Za-z0-9_-]+\/[A-Za-z0-9_.-]+$/.test(repo) && tag.test(release), 'release');
  return 'https://github.com/' + repo + '/releases/download/' + release + '/' +
    entry.pluginId + '-' + entry.version + '.uipilot-plugin';
}

function validate(payload, repo, platform = 'windows') {
  requireValid(['windows', 'macos'].includes(platform), 'target');
  const mac = platform === 'macos';
  fields(payload, 'schemaVersion sequence batchId generatedAt plugins' + (mac ? ' platform' : ''));
  if (mac) requireValid(payload.platform === 'darwin-aarch64', 'platform');
  const { schemaVersion, sequence, batchId, generatedAt, plugins } = payload;
  requireValid(schemaVersion === (mac ? 2 : 1) && Number.isSafeInteger(sequence) && sequence > 0, 'schema or sequence');
  requireValid(tag.test(batchId) && typeof generatedAt === 'string' && generatedAt.endsWith('Z') &&
    Number.isFinite(Date.parse(generatedAt)), 'batch');
  requireValid(Array.isArray(plugins) && plugins.length > 0, 'plugins');
  const seen = new Set();
  for (const entry of plugins) {
    fields(entry, 'pluginId version minimumHostVersion supportedPlatforms url size sha256 notes');
    const { pluginId, supportedPlatforms, size, url, sha256, notes } = entry;
    requireValid(allowed.some(e => e.pluginId === pluginId && e.platforms.includes(platform)) && !seen.has(pluginId), 'pluginId');
    seen.add(pluginId);
    version(entry.version);
    version(entry.minimumHostVersion);
    requireValid(Array.isArray(supportedPlatforms) && supportedPlatforms.includes(platform) &&
      supportedPlatforms.every(p => p === 'windows' || p === 'macos') &&
      new Set(supportedPlatforms).size === supportedPlatforms.length, 'supportedPlatforms');
    requireValid(Number.isInteger(size) && size > 0 && size <= 16 * 1024 * 1024, 'size');
    requireValid(typeof sha256 === 'string' && /^[0-9a-f]{64}$/.test(sha256), 'sha256');
    requireValid(typeof notes === 'string' && notes.trim(), 'notes');
    requireValid(url === asset(repo, url.split('/').at(-2), entry), 'url');
  }
  return payload;
}

export function verifyCatalog(wire, { repo, publicKey, platform }) {
  const envelope = strictJson(wire);
  fields(envelope, 'keyId payload signature');
  requireValid(envelope.keyId === keyId, 'keyId');
  const bytes = decode(envelope.payload);
  const key = createPublicKey({ format: 'jwk', key: { kty: 'OKP', crv: 'Ed25519',
    x: decode(publicKey, 32).toString('base64url') } });
  requireValid(verify(null, bytes, key, decode(envelope.signature, 64)), 'signature');
  return validate(strictJson(new TextDecoder('utf-8', { fatal: true }).decode(bytes)), repo, platform);
}

function updatedCatalog(options, generatedAt) {
  const { repo, batchId, changes, baseline, seed, platform = 'windows' } = options;
  const mac = platform === 'macos';
  const previous = baseline == null ? { sequence: 0, plugins: [] } : verifyCatalog(baseline, options);
  const plugins = new Map(previous.plugins.map(item => [item.pluginId, item]));
  if (seed != null) {
    requireValid(mac && !baseline, 'seed');
    const win = verifyCatalog(seed, { ...options, platform: 'windows' });
    for (const item of win.plugins) {
      if (item.supportedPlatforms.includes('macos')) plugins.set(item.pluginId, item);
    }
  }
  requireValid(changes.length && new Set(changes.map(item => item.pluginId)).size === changes.length, 'selection');
  for (const change of changes) {
    const old = plugins.get(change.pluginId);
    requireValid(!old || (seed && change.version === old.version) || newer(change.version, old.version), 'version must increase');
    plugins.set(change.pluginId, { ...change, url: asset(repo, batchId, change) });
  }
  return validate({ schemaVersion: mac ? 2 : 1, ...(mac && { platform: 'darwin-aarch64' }), sequence: previous.sequence + 1,
    batchId, generatedAt, plugins: [...plugins.values()] }, repo, platform);
}

export function createCatalog(options) {
  const { privateKey } = options;
  const bytes = Buffer.from(JSON.stringify(updatedCatalog(options, new Date().toISOString())));
  const wire = JSON.stringify({ keyId, payload: bytes.toString('base64'),
    signature: sign(null, bytes, privateKey).toString('base64') });
  verifyCatalog(wire, options);
  return wire;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const options = JSON.parse(readFileSync(0, 'utf8'));
    if (options.next != null) {
      const next = verifyCatalog(options.next, options);
      requireValid(isDeepStrictEqual(next, updatedCatalog(options, next.generatedAt)), 'changed baseline');
    } else if (options.changes) {
      options.privateKey = readFileSync(options.keyFile);
      process.stdout.write(createCatalog(options));
    } else {
      process.stdout.write(JSON.stringify(verifyCatalog(options.baseline, options)));
    }
  } catch {
    console.error('官方插件目录校验或签名失败，请检查来源、版本和密钥。');
    process.exitCode = 1;
  }
}
