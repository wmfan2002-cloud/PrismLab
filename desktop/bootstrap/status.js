// PrismLab Desktop bootstrap status. The native shell navigates here with ?title=&message= (bootstrap_url in
// src-tauri/src/main.rs). Text is only assigned through textContent. The visual state comes from an optional
// ?state= or from the known lifecycle titles; an unknown title still renders as a plain notice.
(function () {
  'use strict';
  var STATES = {
    connecting: { label: '连接中', busy: true },
    recovering: { label: '正在恢复', busy: true },
    closing: { label: '正在退出', busy: true },
    attached: { label: '已连接现有后台', busy: false },
    warning: { label: '需要核对', busy: false },
    error: { label: '无法打开', busy: false },
    info: { label: '提示', busy: false }
  };
  var TITLES = {
    '正在打开工作台': 'connecting',
    '正在恢复本地服务': 'recovering',
    '正在退出': 'closing',
    '退出状态需要核对': 'warning',
    '后台版本需要核对': 'warning',
    '暂时无法打开工作台': 'error'
  };
  function own(map, key) { return key !== null && Object.prototype.hasOwnProperty.call(map, key); }

  var query = new URLSearchParams(window.location.search);
  var title = query.get('title') || '正在打开工作台';
  var message = query.get('message') || '正在核对本地服务与工作区。';
  var requested = query.get('state');
  var state = own(STATES, requested) ? requested : own(TITLES, title) ? TITLES[title] : 'info';

  document.body.setAttribute('data-state', state);
  document.getElementById('state').textContent = STATES[state].label;
  document.getElementById('title').textContent = title;
  document.getElementById('message').textContent = message;
  document.getElementById('progress').hidden = !STATES[state].busy;
  // Retry guidance only helps on errors, and only when the message does not already explain reopening.
  document.getElementById('help').hidden = state !== 'error' || message.indexOf('重新打开') !== -1;
  var version = query.get('version');
  document.getElementById('version').textContent = version && version.length <= 64 ? 'Desktop ' + version : 'Desktop';
  var choice = query.get('choice');
  var actions = document.getElementById('actions');
  var useExisting = document.getElementById('use-existing');
  var recheck = document.getElementById('recheck');
  var actionError = document.getElementById('action-error');
  var busy = false;
  actions.hidden = state !== 'warning' || !/^[a-f0-9]{32}$/i.test(choice || '');
  async function choose(existing) {
    if (actions.hidden || busy) return;
    busy = true; useExisting.disabled = true; recheck.disabled = true; actionError.hidden = true;
    try {
      if (!window.__TAURI_INTERNALS__ || typeof window.__TAURI_INTERNALS__.invoke !== 'function') throw new Error('desktop_only');
      await window.__TAURI_INTERNALS__.invoke('choose_existing_service', { promptId: choice, useExisting: existing });
      // Accepted is not yet connected. Keep both controls locked until the native owner navigates.
    } catch (_) {
      busy = false; useExisting.disabled = false; recheck.disabled = false;
      actionError.textContent = '无法提交当前选择；此提示可能已失效。可重新检查，或关闭窗口后重新打开。';
      actionError.hidden = false;
    }
  }
  useExisting.addEventListener('click', function () { return choose(true); });
  recheck.addEventListener('click', function () { return choose(false); });
  if (!actions.hidden) recheck.focus();
}());
