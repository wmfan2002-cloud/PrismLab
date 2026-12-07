import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const html = read('../bootstrap/index.html');
const script = read('../bootstrap/status.js');
const IDS = ['state', 'title', 'message', 'progress', 'help', 'version', 'actions', 'use-existing', 'recheck', 'action-error'];
const q = (title, message) => `?title=${encodeURIComponent(title)}${message === undefined ? '' : `&message=${encodeURIComponent(message)}`}`;

function render(search, invoke) {
  const nodes = Object.fromEntries(IDS.map(id => [id, {
    textContent: '', hidden: ['help', 'actions', 'action-error'].includes(id), disabled: false, focused: false,
    handlers: {}, addEventListener(name, handler) { this.handlers[name] = handler; }, focus() { this.focused = true; },
  }]));
  const body = { attributes: {}, setAttribute(name, value) { this.attributes[name] = String(value); } };
  vm.runInNewContext(script, { URLSearchParams, window: { location: { search }, ...(invoke ? { __TAURI_INTERNALS__: { invoke } } : {}) }, document: { body, getElementById: id => nodes[id] } });
  return { ...nodes, state: body.attributes['data-state'] };
}

test('bootstrap keeps the lifecycle title and message as plain text', () => {
  const page = render('');
  assert.deepEqual([page.title.textContent, page.message.textContent], ['正在打开工作台', '正在核对本地服务与工作区。']);
  assert.deepEqual([page.state, page.progress.hidden, page.help.hidden], ['connecting', false, true]);
  const markup = '<img src=x onerror=alert(1)>';
  const custom = render(q('未知状态', markup));
  assert.deepEqual([custom.state, custom.message.textContent, custom.progress.hidden], ['info', markup, true]);
  assert.doesNotMatch(script, /innerHTML|insertAdjacentHTML|document\.write|eval\(/);
});

test('every lifecycle message title maps to a known visual state', () => {
  const titles = [...read('../src-tauri/src/lifecycle.rs').matchAll(/Event::Message\(\s*"([^"]+)"/g)].map(m => m[1]);
  assert.ok(titles.length >= 4, 'lifecycle titles were not found');
  for (const title of titles) assert.notEqual(render(q(title)).state, 'info', title);
});

test('errors show retry guidance unless the message already explains reopening', () => {
  assert.deepEqual([render(q('暂时无法打开工作台', '端点身份不匹配。')).state, render(q('暂时无法打开工作台', '端点身份不匹配。')).help.hidden], ['error', false]);
  assert.equal(render(q('暂时无法打开工作台', '关闭窗口后可重新打开，检查中断任务。')).help.hidden, true);
  assert.equal(render('?title=x&state=recovering').progress.hidden, false);
  for (const search of ['?title=x&state=__proto__', q('constructor'), q('toString')]) assert.equal(render(search).state, 'info', search);
});

test('upgrade actions require an explicit bounded prompt and default focus to read-only recheck', async () => {
  const choice = 'a'.repeat(32);
  const page = render(q('后台版本需要核对') + '&version=0.1.1&choice=' + choice);
  assert.deepEqual([page.state, page.actions.hidden, page.progress.hidden, page.recheck.focused], ['warning', false, true, true]);
  assert.equal(page.version.textContent, 'Desktop 0.1.1');
  for (const search of ['', q('暂时无法打开工作台') + '&choice=' + choice, q('后台版本需要核对') + '&choice=bad']) {
    const other = render(search, () => { throw new Error('not authorized'); });
    assert.equal(other.actions.hidden, true); await other['use-existing'].handlers.click(); assert.equal(other['action-error'].hidden, true);
  }
});

test('upgrade choice sends only the current prompt once and stays locked while native navigation is pending', async () => {
  const choice = 'b'.repeat(32); const calls = []; let finish;
  const page = render(q('后台版本需要核对') + '&choice=' + choice, (...args) => { calls.push(args); return new Promise(resolve => { finish = resolve; }); });
  const first = page['use-existing'].handlers.click(); await page.recheck.handlers.click();
  assert.equal(calls.length, 1); assert.equal(page.recheck.disabled, true); assert.equal(page['use-existing'].disabled, true);
  assert.deepEqual(JSON.parse(JSON.stringify(calls[0])), ['choose_existing_service', { promptId: choice, useExisting: true }]);
  finish(); await first; assert.equal(page.recheck.disabled, true); assert.equal(page['action-error'].hidden, true);
});

test('recheck is explicit and a rejected or unavailable native bridge does not claim success or expose errors', async () => {
  const choice = 'c'.repeat(32); const calls = [];
  const page = render(q('后台版本需要核对') + '&choice=' + choice, (...args) => { calls.push(args); return Promise.reject(new Error('private-native-detail')); });
  await page.recheck.handlers.click();
  assert.deepEqual(JSON.parse(JSON.stringify(calls[0])), ['choose_existing_service', { promptId: choice, useExisting: false }]);
  assert.equal(page['action-error'].hidden, false); assert.doesNotMatch(page['action-error'].textContent, /private-native-detail/);
  assert.equal(page.recheck.disabled, false); assert.equal(page['use-existing'].disabled, false);
  const browser = render(q('后台版本需要核对') + '&choice=' + choice); await browser['use-existing'].handlers.click();
  assert.equal(browser['action-error'].hidden, false);
});

test('bootstrap stays inside the strict desktop CSP', () => {
  const csp = JSON.parse(read('../src-tauri/tauri.conf.json')).app.security.csp;
  assert.match(csp, /script-src 'self'(;|$)/);
  assert.match(csp, /style-src 'self'(;|$)/);
  assert.doesNotMatch(csp, /unsafe-inline|unsafe-eval/);
  assert.doesNotMatch(html, /<style|\sstyle=|\son[a-z]+=|javascript:/i);
  const scripts = [...html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)];
  assert.deepEqual(scripts.map(m => [m[0].includes('src="status.js"'), m[1].trim()]), [[true, '']]);
  for (const id of IDS) assert.match(html, new RegExp(`id="${id}"`));
  assert.match(read('../bootstrap/style.css'), /prefers-color-scheme: dark[\s\S]*prefers-reduced-motion: reduce/);
});
