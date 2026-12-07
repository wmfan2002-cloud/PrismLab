import { useMemo, useState } from 'react';
import {
  Activity,
  AlertCircle,
  AlertTriangle,
  Info,
  Network,
  RefreshCw,
  Send,
  TerminalSquare,
  Trash2,
  X,
} from 'lucide-react';
import { BrowserActionLedger } from './BrowserActionLedger';
import { isConsoleError, isNetworkError } from './useBrowserSession';
import type { BrowserActionLedgerEntry, BrowserRect, ConsoleEntry, NetworkEntry } from './types';

export type BrowserDiagnosticsDrawerProps = {
  open: boolean;
  pageUrl: string;
  consoleEntries: ConsoleEntry[];
  networkEntries: NetworkEntry[];
  actionLedger?: BrowserActionLedgerEntry[];
  onRefresh: () => void;
  onClear: (kind: 'console' | 'network') => void;
  onClearActionLedger?: () => void;
  onHoverActionRect?: (rect: BrowserRect | null) => void;
  onClose: () => void;
  onSendErrorToChat?: (text: string) => void;
  onSendActionLedgerToChat?: (text: string) => void;
};

type DrawerTab = 'console' | 'network' | 'actions';
type ConsoleFilter = 'all' | 'error' | 'warn' | 'log';

const SENSITIVE_PARAM_RE = /(token|key|secret|password|passwd|auth|code|session|sig|signature|cookie|credential)/i;

function normalizeConsoleBucket(level: string): 'error' | 'warn' | 'log' {
  const lower = level.toLowerCase();
  if (lower === 'error' || lower === 'assert') return 'error';
  if (lower === 'warn' || lower === 'warning') return 'warn';
  return 'log';
}

function formatTime(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return '';
  const date = new Date(timestampMs);
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  const ss = String(date.getSeconds()).padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

function redactSearchParams(searchParams: URLSearchParams): string {
  const redactedParams = new URLSearchParams();
  searchParams.forEach((value, key) => {
    redactedParams.append(key, SENSITIVE_PARAM_RE.test(key) ? '***' : value);
  });
  return redactedParams.toString();
}

export function redactSensitiveUrl(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (!trimmed) return '';
  const hasScheme = /^[a-zA-Z][a-zA-Z\d+\-.]*:/.test(trimmed);
  try {
    if (hasScheme) {
      const parsed = new URL(trimmed);
      const query = redactSearchParams(parsed.searchParams);
      const hasAuthority = /^[a-zA-Z][a-zA-Z\d+\-.]*:\/\//.test(trimmed);
      if (hasAuthority) {
        const base = `${parsed.protocol}//${parsed.host}`;
        const rawAfterAuthority = trimmed.slice(trimmed.indexOf('//') + 2).split(/[?#]/)[0] ?? '';
        const hasExplicitSlash = rawAfterAuthority.includes('/');
        const pathname = parsed.pathname === '/' && !hasExplicitSlash ? '' : parsed.pathname;
        return `${base}${pathname}${query ? `?${query}` : ''}`;
      }
      return `${parsed.protocol}${parsed.pathname}${query ? `?${query}` : ''}`;
    }
    const parsed = new URL(trimmed, 'http://localhost');
    const query = redactSearchParams(parsed.searchParams);
    const pathname = trimmed.startsWith('/') ? parsed.pathname : (trimmed.split(/[?#]/)[0] ?? '');
    return `${pathname}${query ? `?${query}` : ''}`;
  } catch {
    const withoutHash = trimmed.split('#')[0] ?? trimmed;
    const queryIndex = withoutHash.indexOf('?');
    if (queryIndex === -1) return withoutHash;
    const basePart = withoutHash.slice(0, queryIndex);
    const redactedQuery = redactSearchParams(new URLSearchParams(withoutHash.slice(queryIndex + 1)));
    return redactedQuery ? `${basePart}?${redactedQuery}` : basePart;
  }
}

export function redactNetworkPath(entry: NetworkEntry): string {
  const raw = entry.path || entry.url;
  if (!raw) return '/';
  try {
    const parsed = new URL(raw, 'http://localhost');
    const query = redactSearchParams(parsed.searchParams);
    return `${parsed.pathname}${query ? `?${query}` : ''}`;
  } catch {
    return redactSensitiveUrl(raw);
  }
}

function statusTone(entry: NetworkEntry): 'ok' | 'redirect' | 'client' | 'error' | 'pending' {
  if (entry.failed) return 'error';
  if (typeof entry.status !== 'number') return 'pending';
  if (entry.status >= 500) return 'error';
  if (entry.status >= 400) return 'client';
  if (entry.status >= 300) return 'redirect';
  return 'ok';
}

export function formatDiagnosticsForAssistant(
  pageUrl: string,
  consoleEntries: ConsoleEntry[],
  networkEntries: NetworkEntry[],
): string {
  const consoleErrors = consoleEntries.filter(isConsoleError);
  const consoleWarnings = consoleEntries.filter(entry => normalizeConsoleBucket(entry.level) === 'warn');
  const failedNetwork = networkEntries.filter(isNetworkError);

  const lines: string[] = ['请帮我排查内置浏览器中观察到的前端报错与异常请求：'];
  const safePageUrl = redactSensitiveUrl(pageUrl);
  if (safePageUrl) {
    lines.push(`- 页面：${safePageUrl}`);
  }

  const targetConsole = consoleErrors.length > 0 ? consoleErrors : consoleWarnings;
  if (targetConsole.length > 0) {
    lines.push('');
    lines.push(consoleErrors.length > 0 ? '### 控制台错误' : '### 控制台警告');
    for (const entry of targetConsole.slice(-15)) {
      const safeEntryUrl = entry.url ? redactSensitiveUrl(entry.url) : '';
      const loc = safeEntryUrl
        ? ` (${safeEntryUrl}${entry.line != null ? `:${entry.line}` : ''}${entry.column != null ? `:${entry.column}` : ''})`
        : entry.source
          ? ` (${entry.source})`
          : '';
      lines.push(`- [${entry.level}] ${entry.text}${loc}`);
    }
  }

  if (failedNetwork.length > 0) {
    lines.push('');
    lines.push('### 异常网络请求');
    for (const entry of failedNetwork.slice(-15)) {
      const statusPart = entry.failed
        ? entry.error_text || 'FAILED'
        : `${entry.status ?? ''}${entry.status_text ? ` ${entry.status_text}` : ''}`.trim();
      lines.push(`- \`${entry.method.toUpperCase()}\` \`${redactNetworkPath(entry)}\` → ${statusPart}`);
    }
  }

  return lines.join('\n');
}

export function BrowserDiagnosticsDrawer({
  open,
  pageUrl,
  consoleEntries,
  networkEntries,
  actionLedger = [],
  onRefresh,
  onClear,
  onClearActionLedger,
  onHoverActionRect,
  onClose,
  onSendErrorToChat,
  onSendActionLedgerToChat,
}: BrowserDiagnosticsDrawerProps) {
  const [tab, setTab] = useState<DrawerTab>('console');
  const [filter, setFilter] = useState<ConsoleFilter>('all');

  const consoleErrorCount = useMemo(
    () => consoleEntries.filter(isConsoleError).length,
    [consoleEntries],
  );
  const consoleWarnCount = useMemo(
    () => consoleEntries.filter(entry => normalizeConsoleBucket(entry.level) === 'warn').length,
    [consoleEntries],
  );
  const networkErrorCount = useMemo(
    () => networkEntries.filter(isNetworkError).length,
    [networkEntries],
  );
  const actionErrorCount = useMemo(
    () => actionLedger.filter(entry => entry.phase === 'error').length,
    [actionLedger],
  );
  const hasRunningAction = useMemo(
    () => actionLedger.some(entry => entry.phase === 'running'),
    [actionLedger],
  );

  const filteredConsole = useMemo(() => {
    if (filter === 'all') return consoleEntries;
    return consoleEntries.filter(entry => normalizeConsoleBucket(entry.level) === filter);
  }, [consoleEntries, filter]);

  if (!open) return null;

  const canSendErrors = consoleErrorCount > 0 || networkErrorCount > 0 || consoleWarnCount > 0;
  const ledgerSendHandler = onSendActionLedgerToChat ?? onSendErrorToChat;

  return (
    <section className="bp-diag-drawer" aria-label="浏览器诊断">
      <div className="bp-diag-header">
        <div className="bp-diag-tabs" role="tablist" aria-label="诊断视图">
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'console'}
            className="bp-diag-tab"
            data-active={tab === 'console' ? 'true' : undefined}
            onClick={() => setTab('console')}
          >
            <TerminalSquare size={12} aria-hidden="true" />
            <span>控制台</span>
            <span className="bp-diag-count">{consoleEntries.length}</span>
            {consoleErrorCount > 0 ? (
              <span className="bp-diag-err-pill">{consoleErrorCount}</span>
            ) : null}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={tab === 'network'}
            className="bp-diag-tab"
            data-active={tab === 'network' ? 'true' : undefined}
            onClick={() => setTab('network')}
          >
            <Network size={12} aria-hidden="true" />
            <span>网络</span>
            <span className="bp-diag-count">{networkEntries.length}</span>
            {networkErrorCount > 0 ? (
              <span className="bp-diag-err-pill">{networkErrorCount}</span>
            ) : null}
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={tab === 'actions'}
            className="bp-diag-tab"
            data-active={tab === 'actions' ? 'true' : undefined}
            onClick={() => setTab('actions')}
          >
            <Activity size={12} aria-hidden="true" />
            <span>操作轨迹</span>
            <span className="bp-diag-count">{actionLedger.length}</span>
            {hasRunningAction ? (
              <span className="bp-live-dot bp-live-dot-pulse" aria-hidden="true" />
            ) : null}
            {actionErrorCount > 0 ? (
              <span className="bp-diag-err-pill">{actionErrorCount}</span>
            ) : null}
          </button>
        </div>

        <div className="bp-diag-controls">
          {tab === 'console' ? (
            <div className="bp-diag-filters" role="group" aria-label="控制台级别筛选">
              {(
                [
                  { id: 'all', label: '全部' },
                  { id: 'error', label: '错误' },
                  { id: 'warn', label: '警告' },
                  { id: 'log', label: '日志' },
                ] as const
              ).map(option => (
                <button
                  key={option.id}
                  type="button"
                  className="bp-filter-pill"
                  data-active={filter === option.id ? 'true' : undefined}
                  aria-pressed={filter === option.id}
                  onClick={() => setFilter(option.id)}
                >
                  {option.label}
                </button>
              ))}
            </div>
          ) : null}

          {tab !== 'actions' && onSendErrorToChat ? (
            <button
              type="button"
              className="bp-diag-send-btn"
              disabled={!canSendErrors}
              onClick={() =>
                onSendErrorToChat(
                  formatDiagnosticsForAssistant(pageUrl, consoleEntries, networkEntries),
                )
              }
            >
              <Send size={12} aria-hidden="true" />
              <span>报错发到对话</span>
            </button>
          ) : null}

          <button
            type="button"
            className="bp-icon-btn"
            aria-label="刷新诊断"
            title="刷新"
            onClick={onRefresh}
          >
            <RefreshCw size={16} aria-hidden="true" />
          </button>

          {tab !== 'actions' ? (
            <button
              type="button"
              className="bp-icon-btn"
              aria-label={tab === 'console' ? '清空控制台' : '清空网络记录'}
              title={tab === 'console' ? '清空控制台' : '清空网络记录'}
              onClick={() => onClear(tab)}
            >
              <Trash2 size={16} aria-hidden="true" />
            </button>
          ) : null}

          <button
            type="button"
            className="bp-icon-btn"
            aria-label="收起诊断"
            title="收起"
            onClick={onClose}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>
      </div>

      <div className="bp-diag-body" data-tab={tab}>
        {tab === 'actions' ? (
          <BrowserActionLedger
            entries={actionLedger}
            pageUrl={redactSensitiveUrl(pageUrl)}
            onClear={onClearActionLedger}
            onSendToChat={ledgerSendHandler}
            onHoverRect={onHoverActionRect}
          />
        ) : tab === 'console' ? (
          filteredConsole.length === 0 ? (
            <div className="bp-diag-empty">没有匹配的输出</div>
          ) : (
            <ul className="bp-console-list">
              {filteredConsole.map((entry, idx) => {
                const bucket = normalizeConsoleBucket(entry.level);
                const safeEntryUrl = entry.url ? redactSensitiveUrl(entry.url) : '';
                const loc = safeEntryUrl
                  ? `${safeEntryUrl}${entry.line != null ? `:${entry.line}` : ''}`
                  : entry.source || '';
                return (
                  <li
                    key={entry.id ?? (entry.seq !== undefined ? `seq-${entry.seq}` : `${entry.timestamp_ms}-${idx}`)}
                    className="bp-console-row"
                    data-level={bucket}
                  >
                    <span className="bp-console-icon" aria-hidden="true">
                      {bucket === 'error' ? (
                        <AlertCircle size={12} />
                      ) : bucket === 'warn' ? (
                        <AlertTriangle size={12} />
                      ) : (
                        <Info size={12} />
                      )}
                    </span>
                    <div className="bp-console-content">
                      <span className="bp-console-text">{entry.text}</span>
                      {loc ? (
                        <span className="bp-console-loc" title={loc}>
                          {loc}
                        </span>
                      ) : null}
                    </div>
                    <span className="bp-diag-time">{formatTime(entry.timestamp_ms)}</span>
                  </li>
                );
              })}
            </ul>
          )
        ) : networkEntries.length === 0 ? (
          <div className="bp-diag-empty">还没有网络请求</div>
        ) : (
          <ul className="bp-network-list">
            {networkEntries.map((entry, idx) => {
              const tone = statusTone(entry);
              const redactedPath = redactNetworkPath(entry);
              return (
                <li
                  key={entry.request_id ?? entry.id ?? `${entry.timestamp_ms}-${idx}`}
                  className="bp-network-row"
                  data-failed={entry.failed ? 'true' : undefined}
                >
                  <span className="bp-net-method">{entry.method.toUpperCase()}</span>
                  <span className="bp-net-status" data-status-tone={tone}>
                    {entry.failed ? 'ERR' : entry.status != null ? entry.status : '…'}
                  </span>
                  <span className="bp-net-path" title={redactedPath}>
                    {redactedPath}
                  </span>
                  {entry.error_text ? (
                    <span className="bp-net-error" title={entry.error_text}>
                      {entry.error_text}
                    </span>
                  ) : null}
                  {typeof entry.duration_ms === 'number' ? (
                    <span className="bp-net-duration">{Math.round(entry.duration_ms)}ms</span>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </section>
  );
}
