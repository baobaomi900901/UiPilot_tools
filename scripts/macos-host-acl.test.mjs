import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = path => JSON.parse(readFileSync(new URL('../src-tauri/' + path, import.meta.url)));
test('Mac production enables only a local main capability and its core commands', () => {
  const config = read('tauri.macos.conf.json');
  assert.deepEqual(config.app.security.capabilities, ['macos-main']);
  const acl = read('capabilities/macos-main.json');
  assert.deepEqual(acl.platforms, ['macOS']);
  assert.deepEqual(acl.webviews, ['main']);
  assert.equal(acl.remote, undefined);
  assert.deepEqual(acl.permissions.toSorted(), [
    'allow-update-status', 'allow-update-action', 'allow-prepare-official-plugin-update',
    'allow-plugin-share-state', 'allow-plugin-share-select', 'allow-plugin-share-end',
    'allow-mac-builtin-share-begin', 'allow-mac-builtin-share-take-translation', 'allow-mac-builtin-take-selection', 'allow-mac-builtin-language-copy', 'allow-mac-builtin-ocr', 'allow-mac-builtin-translate',
    'allow-mac-home-list', 'allow-mac-home-artwork', 'allow-mac-home-open',
    'allow-list-launcher-processes', 'allow-list-launcher-process-icons', 'allow-stop-launcher-process',
    'allow-list-quicklinks', 'allow-save-quicklink', 'allow-delete-quicklink', 'allow-choose-quicklink-icon',
    'allow-get-host-capabilities', 'allow-hide-launcher', 'allow-launcher-hidden-painted', 'allow-set-settings-pinned', 'allow-load-settings', 'allow-set-theme-preference',
    'allow-search-apps', 'allow-open-plugin-panel', 'allow-plugin-panel-focus-host-input-ack', 'allow-plugin-panel-host-key-enqueue', 'allow-set-plugin-panel-bounds', 'allow-commit-plugin-window-transfer', 'allow-open-plugin-panel-actions', 'allow-submit-plugin-panel', 'allow-close-plugin-panel', 'allow-execute-result', 'allow-execute-result-action', 'allow-retire-result-actions', 'allow-set-web-search-engine', 'allow-save-hotkey', 'allow-set-hotkey-recording',
    'allow-get-macos-login-item', 'allow-set-macos-login-item', 'allow-open-macos-login-item-settings',
    'allow-list-macos-builtin-features', 'allow-set-macos-builtin-enabled',
    'allow-unlock-macos-credentials', 'allow-list-credentials', 'allow-add-credential', 'allow-delete-credential', 'allow-set-credential-enabled', 'allow-save-credential',
    'allow-list-macos-plugins', 'allow-prepare-macos-plugin-install', 'allow-commit-macos-plugin-install',
    'allow-cancel-macos-plugin-install', 'allow-set-macos-plugin-enabled', 'allow-set-macos-plugin-permission',
    'allow-purge-macos-plugin',
    'allow-change-macos-plugin-secret',
    'allow-manage-macos-history-folder', 'allow-get-macos-plugin-secret-status', 'allow-get-message-summary', 'allow-open-message-center', 'allow-read-message-center', 'allow-clear-messages', 'allow-resolve-public-plugin-command-entry', 'allow-get-macos-plugin-diagnostics', 'allow-copy-macos-plugin-diagnostics',
    'allow-list-macos-launcher-image-commands', 'allow-import-macos-launcher-image', 'allow-clear-macos-launcher-image',
    'allow-save-macos-plugin-command', 'allow-set-plugin-favorite', 'allow-set-builtin-feature-favorite',
    'allow-save-macos-plugin-settings', 'allow-remove-macos-plugin',
    'allow-get-launcher-hotkey-status', 'allow-get-translation-selection-settings', 'allow-set-translation-selection-hotkey', 'core:window:allow-start-dragging',
    'core:app:allow-version', 'core:event:allow-listen', 'core:event:allow-unlisten',
  ].toSorted());
  assert.ok(read('capabilities/main.json').permissions.includes('allow-get-host-capabilities'));
});

test('only the Mac main webview may use the two built-in provider services', () => {
  for (const name of ['main', 'find', 'plugin-runtime', 'plugin-panel-content', 'plugin-window-content', 'plugin-window-shell', 'macos-g0', 'macos-g0-overlay', 'macos-screenshot-overlay', 'macos-screenshot-pin-editor']) {
    const { permissions } = read('capabilities/' + name + '.json');
    for (const permission of ['allow-unlock-macos-credentials', 'allow-mac-builtin-share-begin', 'allow-mac-builtin-share-take-translation', 'allow-mac-builtin-take-selection', 'allow-mac-builtin-language-copy', 'allow-mac-builtin-ocr', 'allow-mac-builtin-translate']) {
      assert.ok(!permissions.includes(permission), name);
    }
  }
});

test('Panel menu submission is private to the active Panel and its outstanding ticket', () => {
  for (const name of ['plugin-runtime', 'plugin-panel-content', 'plugin-window-content', 'plugin-window-shell']) {
    assert.ok(!read('capabilities/' + name + '.json').permissions.includes('allow-open-plugin-panel-actions'));
  }
  const owner = readFileSync(new URL('../src-tauri/src/public_plugins/cef_launcher_panel_macos.rs', import.meta.url), 'utf8');
  const dispatch = owner.slice(owner.indexOf('fn dispatch(self:'), owner.indexOf('if body == "host.focus"'));
  assert.match(dispatch, /DocumentPort::Window[\s\S]+?else \{\s*return None;[\s\S]+?return window::basic_renderer_call/);
  assert.match(dispatch, /pending\.as_deref\(\)!=Some\(ticket\) \|\| !self\.current\(\)[\s\S]+?pending\.take\(\)[\s\S]+?emit_to/);
});

test('diagnostic preview and copy are restricted to the trusted Mac main webview', () => {
  for (const name of ['main', 'find', 'plugin-runtime', 'plugin-panel-content', 'plugin-window-content', 'plugin-window-shell', 'macos-g0', 'macos-g0-overlay']) {
    const { permissions } = read('capabilities/' + name + '.json');
    assert.ok(!permissions.includes('allow-manage-macos-history-folder'));
    assert.ok(!permissions.includes('allow-get-macos-plugin-diagnostics'));
    assert.ok(!permissions.includes('allow-copy-macos-plugin-diagnostics'));
  }
});

test('preview grants main and Find separate local IPC routes', () => {
  const [main, find] = read('macos-find-preview-acl.json');
  // The preview grants these commands at runtime; build-time command pruning cannot see that ACL.
  for (const file of ['tauri.conf.json', 'tauri.macos.conf.json', 'tauri.macos-internal.conf.json']) {
    assert.notEqual(read(file).build?.removeUnusedCommands, true);
  }
  for (const acl of [main, find]) {
    assert.deepEqual(acl.platforms, ['macOS']);
    assert.equal(acl.remote, undefined);
    assert.equal(acl.windows, undefined);
  }
  assert.deepEqual(main.webviews, ['main']);
  assert.deepEqual(main.permissions.toSorted(), ['allow-open-find-window']);
  assert.deepEqual(find.webviews, ['find']);
  assert.deepEqual(find.permissions.toSorted(), [
    'allow-cancel-find-query', 'allow-commit-find-ready', 'allow-execute-result', 'allow-get-find-ready-status',
    'allow-hide-find-window', 'allow-load-find-thumbnail', 'allow-open-find-document', 'allow-prepare-find-initialization', 'allow-search-files',
    'allow-set-find-pinned', 'allow-set-find-preview-preference',
    'core:event:allow-listen', 'core:event:allow-unlisten',
  ].toSorted());
  for (const acl of [main, find]) {
    assert.ok(!read('tauri.macos.conf.json').app.security.capabilities.includes(acl.identifier));
  }
});

test('only the interactive public preview Find webview may request Documents access', () => {
  const acl = read('macos-find-documents-acl.json');
  assert.deepEqual(acl.platforms, ['macOS']);
  assert.deepEqual(acl.webviews, ['find']);
  assert.equal(acl.remote, undefined);
  assert.equal(acl.windows, undefined);
  assert.deepEqual(acl.permissions.toSorted(), [
    'allow-get-find-documents-access', 'allow-grant-find-documents-access', 'allow-revoke-find-documents-access',
  ]);
  assert.ok(!read('tauri.macos.conf.json').app.security.capabilities.includes(acl.identifier));
  for (const window of read('macos-find-preview-acl.json')) {
    assert.ok(!window.permissions.some(permission => acl.permissions.includes(permission)));
  }
});

import { waitForBootstrap } from './smoke-platform-bootstrap.mjs';
test('smoke requires both the trusted frontend marker and a clean exit', async () => {
  const run = code => waitForBootstrap(process.execPath, ['-e', code], { log() {} });
  await run("console.error('[UiPilot] main frontend ready')");
  await assert.rejects(run('process.exit(0)'), /ready=false/);
  await assert.rejects(run("console.error('[UiPilot] main frontend ready'); process.exitCode = 2"), /status=2/);
});

test('Mac builtin management checks the main caller before settings access and is absent from other webviews', () => {
  const source = readFileSync(new URL('../src-tauri/src/macos_builtin_management.rs', import.meta.url), 'utf8');
  for (const name of ['list_macos_builtin_features', 'set_macos_builtin_enabled']) {
    const body = source.slice(source.indexOf(`fn ${name}(`)).split('\n}')[0];
    const authorization = body.indexOf('require_main(&window)?;');
    const access = [body.indexOf('window.state'), body.indexOf('window.app_handle()')].filter(index => index >= 0);
    assert.ok(authorization >= 0 && access.length > 0 && access.every(index => authorization < index));
    const permission = 'allow-' + name.replaceAll('_', '-');
    for (const file of ['main', 'find', 'plugin-runtime', 'plugin-panel-content', 'plugin-window-content', 'plugin-window-shell']) {
      assert.ok(!read(`capabilities/${file}.json`).permissions.includes(permission));
    }
  }
});

test('G0 is an explicit local build with separate dashboard and input-only overlay permissions', () => {
  const config = read('tauri.g0.conf.json');
  assert.deepEqual(config.app.security.capabilities, ['macos-g0', 'macos-g0-overlay']);
  assert.equal(config.app.windows[0].url, 'g0.html');
  const dashboard = read('capabilities/macos-g0.json');
  const overlay = read('capabilities/macos-g0-overlay.json');
  for (const acl of [dashboard, overlay]) {
    assert.deepEqual(acl.platforms, ['macOS']);
    assert.equal(acl.remote, undefined);
  }
  assert.deepEqual(dashboard.webviews, ['main']);
  assert.deepEqual(overlay.webviews, ['g0-overlay-*']);
  assert.deepEqual(dashboard.permissions.toSorted(), ['allow-g0-status', 'allow-g0-copy-logs', 'allow-g0-clear-logs', 'allow-g0-passive', 'allow-g0-begin', 'allow-g0-end', 'allow-g0-directory'].toSorted());
  assert.deepEqual(overlay.permissions.toSorted(), ['core:event:allow-listen', 'core:event:allow-unlisten', 'allow-g0-overlay-info', 'allow-g0-overlay-ready', 'allow-g0-end'].toSorted());
  for (const permission of [...dashboard.permissions, ...overlay.permissions].filter(p => p.startsWith('allow-g0-'))) {
    assert.ok(!read('capabilities/macos-main.json').permissions.includes(permission));
  }
});

test('Mac screenshot preview limits capture to the launcher and output to the overlay', () => {
  const security = read('tauri.macos-screenshot.conf.json').app.security;
  const selected = security.capabilities;
  assert.deepEqual(selected, ['macos-main', 'macos-screenshot-main', 'macos-screenshot-overlay', 'macos-screenshot-pin-editor']);
  assert.equal(security.csp.replace(' mac-shot-frame:', ''), read('tauri.conf.json').app.security.csp);
  assert.equal(read('tauri.macos-screenshot.conf.json').identifier, undefined);
  const main = read('capabilities/macos-screenshot-main.json');
  const overlay = read('capabilities/macos-screenshot-overlay.json');
  assert.deepEqual(main.webviews, ['main']);
  assert.deepEqual(main.permissions, ['allow-start-screenshot', 'allow-set-screenshot-hotkey', 'allow-select-screenshot-save-directory', 'allow-set-screenshot-save-directory']);
  assert.deepEqual(overlay.webviews, ['mac-shot-*']);
  const editor = read('capabilities/macos-screenshot-pin-editor.json');
  assert.deepEqual(editor.webviews, ['mac-pin-editor-*']);
  for (const acl of [main, overlay, editor]) {
    assert.deepEqual(acl.platforms, ['macOS']);
    assert.equal(acl.remote, undefined);
    assert.equal(acl.windows, undefined);
    assert.ok(!read('tauri.macos.conf.json').app.security.capabilities.includes(acl.identifier));
  }
  assert.deepEqual(overlay.permissions.filter(p => !p.startsWith('core:')).sort(),
    ['allow-mac-shot-cancel', 'allow-mac-shot-frame', 'allow-mac-shot-info', 'allow-mac-shot-output', 'allow-mac-shot-output-edited', 'allow-mac-shot-preview-painted', 'allow-mac-shot-probe', 'allow-mac-shot-ready', 'allow-mac-shot-select', 'allow-mac-shot-span', 'allow-mac-shot-typing', 'allow-mac-shot-window']);
  assert.ok(!read('capabilities/macos-main.json').permissions.includes('allow-mac-shot-probe'));
  const editorPermissions = editor.permissions.filter(p => !p.startsWith('core:')).sort();
  assert.deepEqual(editorPermissions, ['allow-mac-pin-edit-cancel', 'allow-mac-pin-edit-chrome', 'allow-mac-pin-edit-frame',
    'allow-mac-pin-edit-info', 'allow-mac-pin-edit-output', 'allow-mac-pin-edit-ready', 'allow-mac-pin-edit-typing']);
  for (const action of editorPermissions) {
    assert.ok(!main.permissions.includes(action) && !overlay.permissions.includes(action)
      && !read('capabilities/macos-main.json').permissions.includes(action));
  }
});
