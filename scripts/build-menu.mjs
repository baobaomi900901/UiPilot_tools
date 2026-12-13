// Render to the terminal on stderr. Stdout carries only the selected indices.
import { clearLine, cursorTo, emitKeypressEvents, moveCursor } from 'node:readline';

const [mode, ...labels] = process.argv.slice(2);
const multiple = mode === 'plugins' || mode === 'official';
const input = process.stdin;
const screen = process.stderr;
const selected = new Set();
const rows = multiple ? [...labels, mode === 'official' ? '为所选插件填写说明' : '打包所选插件'] : labels;
let active = 0;
let painted = 0;
let notice = '';

function draw() {
  const height = Math.max(1, (screen.rows || 24) - 4);
  const start = Math.max(0, Math.min(active - height + 1, rows.length - height));
  if (painted) moveCursor(screen, 0, -painted);
  for (const [i, label] of rows.slice(start, start + height).entries()) {
    const index = start + i;
    cursorTo(screen, 0);
    clearLine(screen, 0);
    const mark = multiple && index < labels.length ? (selected.has(index) ? '[x] ' : '[ ] ') : '';
    screen.write((index === active ? '❯ ' : '  ') + mark + label + '\n');
  }
  painted = Math.min(rows.length, height);
  cursorTo(screen, 0);
  clearLine(screen, 0);
  screen.write(notice);
}

function finish(indices) {
  input.off('keypress', onKey);
  input.setRawMode(false);
  input.pause();
  screen.write('\n');
  process.stdout.write(JSON.stringify(indices));
}

function onKey(_, key) {
  if (!key) return;
  if (key.name === 'escape' || (key.ctrl && key.name === 'c')) return finish(null);
  notice = '';
  if (key.name === 'up') active = (active + rows.length - 1) % rows.length;
  else if (key.name === 'down') active = (active + 1) % rows.length;
  else if (key.name === 'return' || key.name === 'enter') {
    if (!multiple) return finish([active]);
    if (active < labels.length) {
      if (selected.has(active)) selected.delete(active);
      else selected.add(active);
    } else if (selected.size) {
      return finish([...selected].sort((a, b) => a - b));
    } else {
      notice = '请先勾选至少一个插件。';
    }
  } else return;
  draw();
}

screen.write(multiple
  ? '选择插件（↑↓ 移动，回车勾选或取消，最后一项继续，Esc 退出）\n'
  : (mode === 'batch' ? '选择发布批次' : mode === 'platform' ? '选择发布平台' : mode === 'edition' ? '选择构建版本' : mode === 'components' ? '选择截图组件' : '选择构建目标') + '（↑↓ 移动，回车确认，Esc 退出）\n');
emitKeypressEvents(input);
input.setRawMode(true);
input.on('keypress', onKey);
draw();
