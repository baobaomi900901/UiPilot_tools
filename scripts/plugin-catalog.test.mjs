import { generateKeyPairSync, sign } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createCatalog, verifyCatalog } from './plugin-catalog.mjs';

const keys = generateKeyPairSync('ed25519');
const publicKey = keys.publicKey.export({ format: 'jwk' }).x;
const options = {
  repo: 'uipilot-test/plugins',
  publicKey: Buffer.from(publicKey, 'base64url').toString('base64'),
  privateKey: keys.privateKey,
  batchId: 'plugins-20261212-01',
};
const changes = ['notes', 'pomodoro', 'clipboard-history'].map(name => ({
  pluginId: 'com.uipilot.' + name, version: '1.0.9', minimumHostVersion: '0.22.1',
  supportedPlatforms: ['windows', 'macos'], size: 99, sha256: 'a'.repeat(64), notes: '改进',
}));

test('shared raw signature fixture', () => {
  const sample = JSON.parse(readFileSync(new URL('../tests/fixtures/updates/catalog-v1.json', import.meta.url)));
  const catalog = verifyCatalog(JSON.stringify(sample.envelope), sample);
  assert.equal(catalog.plugins.length, 3);
  assert.equal(catalog.sequence, 1);
});

test('one numeric upgrade preserves both fixed older links', () => {
  const baseline = createCatalog({ ...options, changes });
  const updated = createCatalog({ ...options, baseline, batchId: 'plugins-20261212-02',
    changes: [{ ...changes[0], version: '1.0.10' }] });
  const current = verifyCatalog(updated, options);
  assert.equal(current.sequence, 2);
  assert.equal(current.plugins[0].version, '1.0.10');
  assert.deepEqual(current.plugins.slice(1), verifyCatalog(baseline, options).plugins.slice(1));
  assert.throws(() => createCatalog({ ...options, changes, baseline }));
  assert.throws(() => createCatalog({ ...options, changes, baseline: updated }));
});

test('reject bad identities, metadata, size and duplicates', () => {
  for (const delta of [{ pluginId: 'com.uipilot.ocr' }, { version: '1.0.0-beta' },
    { size: 16777217 }, { notes: ' ' }, { supportedPlatforms: ['macos'] },
    { minimumHostVersion: '1.2' }, { sha256: 'a' }]) {
    assert.throws(() => createCatalog({ ...options, changes: [{ ...changes[0], ...delta }] }));
  }
  for (const selection of [[], [changes[0], changes[0]]]) {
    assert.throws(() => createCatalog({ ...options, changes: selection }));
  }
});

test('reject tampering, wrong key, duplicate fields, signed URL substitution and invalid schema', () => {
  const wire = createCatalog({ ...options, changes });
  const envelope = JSON.parse(wire);
  for (const input of [wire.replace('official-v1', 'bad'), wire.replace('{', '{"keyId":"official-v1",'),
    JSON.stringify({ ...envelope, signature: Buffer.alloc(64).toString('base64') })]) {
    assert.throws(() => verifyCatalog(input, options));
  }
  const text = Buffer.from(envelope.payload, 'base64').toString();
  for (const raw of [text.replace('{', '{"sequence":1,'), text.replace('github.com', 'fake.com'),
    text.replace('schemaVersion":1', 'schemaVersion":2'), text.replace('sequence":1','sequence":0')]) {
    const payload = Buffer.from(raw);
    assert.throws(() => verifyCatalog(JSON.stringify({ keyId: 'official-v1', payload: payload.toString('base64'),
      signature: sign(null, payload, keys.privateKey).toString('base64') }), options));
  }
});

test('Mac names its target inside signed bytes, supports dedicated packages and rejects cross replay', () => {
  const mac = { ...options, platform: 'macos' };
  const baseline = createCatalog({ ...options, changes });
  const first = createCatalog({ ...mac, seed: baseline, batchId: 'plugins-20261212-02',
    changes: [{ ...changes[0], supportedPlatforms: ['macos'] }] });
  const parsed = verifyCatalog(first, mac);
  assert.equal(parsed.platform, 'darwin-aarch64');
  assert.equal(parsed.schemaVersion, 2);
  assert.equal(parsed.plugins.length, 3);
  assert.throws(() => verifyCatalog(first, options));
  assert.throws(() => verifyCatalog(baseline, mac));
  assert.throws(() => createCatalog({ ...mac, changes: [{ ...changes[0], supportedPlatforms: ['windows'] }] }));
  assert.throws(() => createCatalog({ ...mac, changes, baseline: first }));
});
