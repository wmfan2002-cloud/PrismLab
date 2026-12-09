import { Fragment, useEffect, useMemo, useSyncExternalStore, type ReactNode } from 'react';
import {
  AlertTriangle,
  ArrowRight,
  ArrowUpCircle,
  CheckCircle2,
  Download,
  ExternalLink,
  History,
  Info,
  RefreshCw,
  ShieldCheck,
} from 'lucide-react';
import {
  ApiClient,
  asApiError,
  readToken,
  type AppUpdateChangelogEntry,
  type AppUpdateDownloadState,
  type AppUpdateInstallAction,
  type AppUpdateStatus,
  type AppUpdateView,
} from '../api';
import { useLabActivity } from '../labActivity';
import { Button, Hint, InlineLoading, Modal, ModalFooter, Notice, publishToast } from '../ui';

export const APP_UPDATE_INITIAL_DELAY_MS = 1500;
export const APP_UPDATE_CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
const APP_UPDATE_DOWNLOAD_POLL_MS = 500;
const OFFICIAL_WEBSITE_URL = 'https://prismlab.wmxs.tech/';
const GITHUB_RELEASES_URL = 'https://github.com/wmfan2002-cloud/PrismLab/releases';

export type AppUpdateApi = Partial<
  Pick<
    ApiClient,
    'appUpdate' | 'checkAppUpdate' | 'downloadAppUpdate' | 'installAppUpdate' | 'openAppUpdateDownload'
  >
>;

export interface AppUpdateStoreSnapshot {
  view: AppUpdateView | null;
  checking: boolean;
  downloading: boolean;
  downloadError: string | null;
  downloadOpened: boolean;
  modalOpen: boolean;
  connected: boolean;
  hasCheckApi: boolean;
  hasDownloadApi: boolean;
  modalHostCount: number;
}

type InternalStoreState = {
  view: AppUpdateView | null;
  checking: boolean;
  downloading: boolean;
  downloadError: string | null;
  downloadOpened: boolean;
  modalOpen: boolean;
  connected: boolean;
  api: AppUpdateApi | null;
  modalHostCount: number;
};

const INITIAL_STATE: InternalStoreState = {
  view: null,
  checking: false,
  downloading: false,
  downloadError: null,
  downloadOpened: false,
  modalOpen: false,
  connected: false,
  api: null,
  modalHostCount: 0,
};

let state: InternalStoreState = { ...INITIAL_STATE };
let cachedSnapshot: AppUpdateStoreSnapshot = buildSnapshot(state);
let checkEpoch = 0;
let inFlightCheck: Promise<AppUpdateView | null> | null = null;
let inFlightCheckEpoch: number | null = null;
let autoCheckTimestamps = new WeakMap<AppUpdateApi, number>();
let fallbackApiToken: string | null = null;
let fallbackApiClient: ApiClient | null = null;
const listeners = new Set<() => void>();

function buildSnapshot(source: InternalStoreState): AppUpdateStoreSnapshot {
  return {
    view: source.view,
    checking: source.checking,
    downloading: source.downloading,
    downloadError: source.downloadError,
    downloadOpened: source.downloadOpened,
    modalOpen: source.modalOpen,
    connected: source.connected,
    hasCheckApi: typeof source.api?.checkAppUpdate === 'function',
    hasDownloadApi: typeof source.api?.openAppUpdateDownload === 'function',
    modalHostCount: source.modalHostCount,
  };
}

function emit(): void {
  cachedSnapshot = buildSnapshot(state);
  for (const listener of listeners) listener();
}

function patchState(patch: Partial<InternalStoreState>): void {
  let changed = false;
  for (const key of Object.keys(patch) as (keyof InternalStoreState)[]) {
    if (state[key] !== patch[key]) {
      changed = true;
      break;
    }
  }
  if (!changed) return;
  state = { ...state, ...patch };
  emit();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): AppUpdateStoreSnapshot {
  return cachedSnapshot;
}

/** Shared hook for sidebar and settings update indicators. */
export function useAppUpdateState(): AppUpdateStoreSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/** Resets shared update state between isolated unit tests. */
export function resetAppUpdateStore(): void {
  checkEpoch += 1;
  inFlightCheck = null;
  inFlightCheckEpoch = null;
  autoCheckTimestamps = new WeakMap<AppUpdateApi, number>();
  fallbackApiToken = null;
  fallbackApiClient = null;
  state = { ...INITIAL_STATE };
  emit();
}

function resolveFallbackApi(): AppUpdateApi | null {
  if (typeof window === 'undefined') return null;
  const token = readToken();
  if (!token) return null;
  if (fallbackApiClient && fallbackApiToken === token) return fallbackApiClient;
  fallbackApiToken = token;
  fallbackApiClient = new ApiClient(token);
  return fallbackApiClient;
}

function resolveActiveApi(overrideApi?: AppUpdateApi | null): AppUpdateApi | null {
  return overrideApi ?? state.api ?? resolveFallbackApi();
}

export function normalizeVersion(version?: string | null): string {
  const trimmed = version?.trim() ?? '';
  if (!trimmed) return '';
  return trimmed.replace(/^v/i, '');
}

export function formatVersionTag(version?: string | null): string {
  const normalized = normalizeVersion(version);
  return normalized ? `v${normalized}` : '';
}

function safeExternalUrl(raw?: string | null): string | null {
  const value = raw?.trim() ?? '';
  if (!value) return null;
  try {
    const parsed = new URL(value);
    if (parsed.protocol === 'https:' || parsed.protocol === 'http:') {
      return parsed.toString();
    }
  } catch {
    /* ignore invalid or placeholder URLs */
  }
  return null;
}

function formatReleaseDate(raw?: string | null): string | null {
  const trimmed = raw?.trim() ?? '';
  if (!trimmed) return null;
  const isoDay = /^(\d{4}-\d{2}-\d{2})/.exec(trimmed);
  if (isoDay) return isoDay[1];
  return trimmed;
}

function formatCheckedTime(ms?: number | null): string | null {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return null;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return null;
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  return `${hh}:${mm}`;
}

export function openAppUpdateModal(): void {
  patchState({ modalOpen: true, downloadError: null, downloadOpened: false });
}

export function closeAppUpdateModal(): void {
  patchState({ modalOpen: false, downloadError: null });
}

/**
 * Checks for an application update via `POST /api/v1/app/update/check`.
 * Quiet background checks never emit noisy toasts and preserve known available updates on transient failures.
 */
export async function checkAppUpdateNow(
  overrideApi?: AppUpdateApi | null,
  options?: { quiet?: boolean; signal?: AbortSignal },
): Promise<AppUpdateView | null> {
  const client = resolveActiveApi(overrideApi);
  if (!client || typeof client.checkAppUpdate !== 'function') return state.view;
  if (inFlightCheck) return inFlightCheck;

  const epoch = ++checkEpoch;
  const quiet = Boolean(options?.quiet);
  patchState({ checking: true, downloadError: null, downloadOpened: false });
  inFlightCheckEpoch = epoch;

  const request = (async (): Promise<AppUpdateView | null> => {
    try {
      const next = await client.checkAppUpdate!(options?.signal);
      if (epoch !== checkEpoch || options?.signal?.aborted) return state.view;
      autoCheckTimestamps.set(client, Date.now());
      patchState({ view: next, checking: false });
      return next;
    } catch (failure) {
      if (epoch !== checkEpoch || options?.signal?.aborted) return state.view;
      const apiError = asApiError(failure);
      if (apiError.code === 'aborted') {
        patchState({ checking: false });
        return state.view;
      }
      autoCheckTimestamps.set(client, Date.now());
      // Keep an already discovered update visible if a periodic quiet re-check transiently fails.
      if (quiet && state.view?.status === 'available') {
        patchState({ checking: false });
        return state.view;
      }
      const fallbackView: AppUpdateView = {
        current_version: state.view?.current_version ?? '',
        status: 'error',
        latest_version: state.view?.latest_version ?? null,
        release_notes: state.view?.release_notes ?? null,
        release_date: state.view?.release_date ?? null,
        download_url: state.view?.download_url ?? null,
        release_page_url: state.view?.release_page_url ?? null,
        manifest_url: state.view?.manifest_url ?? '',
        configured: state.view?.configured ?? false,
        checked_at_ms: Date.now(),
        error: apiError.message,
      };
      patchState({ view: fallbackView, checking: false });
      return fallbackView;
    } finally {
      if (inFlightCheckEpoch === epoch) {
        inFlightCheck = null;
        inFlightCheckEpoch = null;
      }
    }
  })();

  inFlightCheck = request;
  return request;
}

export async function openAppUpdateDownloadNow(overrideApi?: AppUpdateApi | null): Promise<boolean> {
  const client = resolveActiveApi(overrideApi);
  if (!client || typeof client.openAppUpdateDownload !== 'function') {
    patchState({ downloadError: '当前环境无法打开下载链接' });
    return false;
  }
  if (state.downloading) return false;
  patchState({ downloading: true, downloadError: null, downloadOpened: false });
  try {
    const result = await client.openAppUpdateDownload();
    if (!result?.opened) {
      patchState({
        downloading: false,
        downloadOpened: false,
        downloadError: result?.message?.trim() || '打开下载链接失败，请重试',
      });
      return false;
    }
    patchState({ downloading: false, downloadOpened: true, downloadError: null });
    publishToast({
      id: 'app-update-download-opened',
      message: '已打开下载页面',
      tone: 'success',
      durationMs: 2800,
    });
    return true;
  } catch (failure) {
    patchState({
      downloading: false,
      downloadOpened: false,
      downloadError: asApiError(failure).message,
    });
    return false;
  }
}

export async function startAppUpdateDownloadNow(overrideApi?: AppUpdateApi | null): Promise<boolean> {
  const client = resolveActiveApi(overrideApi);
  if (!client || typeof client.downloadAppUpdate !== 'function') {
    return openAppUpdateDownloadNow(overrideApi);
  }
  if (state.downloading) return false;
  patchState({ downloading: true, downloadError: null, downloadOpened: false });
  try {
    const next = await client.downloadAppUpdate();
    patchState({ view: next, downloading: false, downloadError: next.download?.error ?? null });
    return true;
  } catch (failure) {
    patchState({
      downloading: false,
      downloadError: asApiError(failure).message,
    });
    return false;
  }
}

export async function installAppUpdateNow(overrideApi?: AppUpdateApi | null): Promise<boolean> {
  const client = resolveActiveApi(overrideApi);
  const isDmg = state.view?.install_action === 'open_dmg';
  if (!client || typeof client.installAppUpdate !== 'function') {
    patchState({
      downloadError: isDmg
        ? '当前环境不支持直接打开磁盘映像，请使用浏览器下载。'
        : '当前环境不支持直接启动安装程序，请使用浏览器下载。',
    });
    return false;
  }
  if (state.downloading) return false;
  patchState({ downloading: true, downloadError: null });
  try {
    const result = await client.installAppUpdate();
    const isDmgAfter = state.view ? state.view.install_action === 'open_dmg' : isDmg;
    if (!result?.launched) {
      patchState({
        downloading: false,
        downloadError: isDmgAfter
          ? '未能打开磁盘映像，请重试或在浏览器中手动下载安装。'
          : '未能启动安装程序，请尝试在浏览器中下载安装。',
      });
      return false;
    }
    if (state.view) {
      patchState({
        downloading: false,
        view: {
          ...state.view,
          download: {
            ...(state.view.download ?? { phase: 'installing', downloaded_bytes: 0 }),
            phase: 'installing',
            error: null,
          },
        },
      });
    } else {
      patchState({ downloading: false });
    }
    publishToast({
      id: 'app-update-installer-launched',
      message: isDmgAfter
        ? '已打开磁盘映像，请将 PrismLab 拖入“应用程序”文件夹完成升级'
        : '已启动安装程序，请按向导完成升级',
      tone: 'success',
      durationMs: 4000,
    });
    return true;
  } catch (failure) {
    patchState({
      downloading: false,
      downloadError: asApiError(failure).message,
    });
    return false;
  }
}

function formatBytes(bytes?: number | null): string {
  if (typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/* Safe, lightweight Markdown / bullet renderer for release notes (zero raw HTML). */
type ReleaseNoteBlock =
  | { kind: 'heading'; text: string }
  | { kind: 'ul'; items: string[] }
  | { kind: 'ol'; items: string[] }
  | { kind: 'hr' }
  | { kind: 'paragraph'; text: string };

function parseReleaseNoteBlocks(source: string): ReleaseNoteBlock[] {
  const lines = source.replace(/\r\n?/g, '\n').split('\n');
  const blocks: ReleaseNoteBlock[] = [];
  let index = 0;

  while (index < lines.length) {
    const rawLine = lines[index];
    const trimmed = rawLine.trim();
    if (!trimmed) {
      index += 1;
      continue;
    }
    if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) {
      blocks.push({ kind: 'hr' });
      index += 1;
      continue;
    }
    const headingMatch = /^#{1,4}\s+(.+)$/.exec(trimmed);
    if (headingMatch) {
      blocks.push({ kind: 'heading', text: headingMatch[1].trim() });
      index += 1;
      continue;
    }
    if (/^[-*•]\s+/.test(trimmed)) {
      const items: string[] = [];
      while (index < lines.length) {
        const line = lines[index].trim();
        const itemMatch = /^[-*•]\s+(.+)$/.exec(line);
        if (!itemMatch) break;
        items.push(itemMatch[1].trim());
        index += 1;
      }
      if (items.length > 0) blocks.push({ kind: 'ul', items });
      continue;
    }
    if (/^\d+\.\s+/.test(trimmed)) {
      const items: string[] = [];
      while (index < lines.length) {
        const line = lines[index].trim();
        const itemMatch = /^\d+\.\s+(.+)$/.exec(line);
        if (!itemMatch) break;
        items.push(itemMatch[1].trim());
        index += 1;
      }
      if (items.length > 0) blocks.push({ kind: 'ol', items });
      continue;
    }
    const paragraphLines: string[] = [];
    while (index < lines.length) {
      const line = lines[index].trim();
      if (
        !line ||
        /^#{1,4}\s+/.test(line) ||
        /^[-*•]\s+/.test(line) ||
        /^\d+\.\s+/.test(line) ||
        /^(-{3,}|\*{3,}|_{3,})$/.test(line)
      ) {
        break;
      }
      paragraphLines.push(line);
      index += 1;
    }
    if (paragraphLines.length > 0) {
      blocks.push({ kind: 'paragraph', text: paragraphLines.join(' ') });
    }
  }

  return blocks;
}

function renderInlineMarkdown(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const tokenPattern = /(`[^`]+`|\*\*[^*]+\*\*|\[[^\]]+\]\([^)]+\))/g;
  let lastIndex = 0;
  let keyIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = tokenPattern.exec(text)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(<Fragment key={`t-${keyIndex++}`}>{text.slice(lastIndex, match.index)}</Fragment>);
    }
    const token = match[0];
    if (token.startsWith('`') && token.endsWith('`')) {
      nodes.push(
        <code key={`c-${keyIndex++}`} className="app-update-inline-code">
          {token.slice(1, -1)}
        </code>,
      );
    } else if (token.startsWith('**') && token.endsWith('**')) {
      nodes.push(<strong key={`b-${keyIndex++}`}>{token.slice(2, -2)}</strong>);
    } else if (token.startsWith('[')) {
      const linkMatch = /^\[([^\]]+)\]\(([^)]+)\)$/.exec(token);
      if (linkMatch) {
        const href = safeExternalUrl(linkMatch[2]);
        if (href) {
          nodes.push(
            <a
              key={`a-${keyIndex++}`}
              href={href}
              target="_blank"
              rel="noopener noreferrer"
              className="app-update-notes-link"
            >
              {linkMatch[1]}
            </a>,
          );
        } else {
          nodes.push(<Fragment key={`l-${keyIndex++}`}>{linkMatch[1]}</Fragment>);
        }
      }
    }
    lastIndex = match.index + token.length;
  }

  if (lastIndex < text.length) {
    nodes.push(<Fragment key={`t-${keyIndex++}`}>{text.slice(lastIndex)}</Fragment>);
  }
  return nodes;
}

function ReleaseNotesContent({ markdown }: { markdown?: string | null }) {
  const blocks = useMemo(() => {
    const trimmed = markdown?.trim() ?? '';
    return trimmed ? parseReleaseNoteBlocks(trimmed) : [];
  }, [markdown]);

  if (blocks.length === 0) {
    return <p className="app-update-notes-empty">暂无更新说明</p>;
  }

  return (
    <div className="app-update-notes-markdown">
      {blocks.map((block, index) => {
        if (block.kind === 'heading') {
          return <h4 key={`h-${index}`}>{renderInlineMarkdown(block.text)}</h4>;
        }
        if (block.kind === 'hr') {
          return <hr key={`hr-${index}`} className="app-update-notes-divider" />;
        }
        if (block.kind === 'ul') {
          return (
            <ul key={`ul-${index}`}>
              {block.items.map((item, itemIndex) => (
                <li key={`uli-${itemIndex}`}>{renderInlineMarkdown(item)}</li>
              ))}
            </ul>
          );
        }
        if (block.kind === 'ol') {
          return (
            <ol key={`ol-${index}`}>
              {block.items.map((item, itemIndex) => (
                <li key={`oli-${itemIndex}`}>{renderInlineMarkdown(item)}</li>
              ))}
            </ol>
          );
        }
        return <p key={`p-${index}`}>{renderInlineMarkdown(block.text)}</p>;
      })}
    </div>
  );
}

function ChangelogHistoryCard({
  entries,
  currentVersion,
  releasePageUrl,
}: {
  entries: AppUpdateChangelogEntry[];
  currentVersion?: string | null;
  releasePageUrl?: string | null;
}) {
  if (entries.length === 0) return null;
  const normalizedCurrent = normalizeVersion(currentVersion);
  const allReleasesLink = releasePageUrl || GITHUB_RELEASES_URL;

  return (
    <section className="app-update-notes-card" aria-label="更新日志">
      <header className="app-update-notes-header">
        <span className="app-update-progress-status">
          <History size={12} strokeWidth={1.75} aria-hidden="true" />
          更新日志
        </span>
        <a
          href={allReleasesLink}
          target="_blank"
          rel="noopener noreferrer"
          className="app-update-release-link"
        >
          <span>GitHub Releases</span>
          <ExternalLink size={12} strokeWidth={1.75} aria-hidden="true" />
        </a>
      </header>
      <div className="app-update-changelog-list">
        {entries.map((entry, idx) => {
          const entryVersion = normalizeVersion(entry.version);
          const isCurrent = normalizedCurrent !== '' && entryVersion === normalizedCurrent;
          const entryDate = formatReleaseDate(entry.date);
          const entryLink = safeExternalUrl(entry.release_page_url);
          return (
            <article key={`${entry.version}-${idx}`} className="app-update-changelog-entry">
              <div className="app-update-changelog-meta">
                <span className={`app-update-version-pill${isCurrent ? ' is-latest' : ''}`}>
                  {formatVersionTag(entry.version)}
                  {isCurrent ? ' · 当前' : ''}
                </span>
                {entry.title && <span className="app-update-changelog-title">{entry.title}</span>}
                {entryDate && <span className="app-update-meta-date">{entryDate}</span>}
                {entryLink && (
                  <a
                    href={entryLink}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="app-update-release-link"
                  >
                    <span>详情</span>
                    <ExternalLink size={11} strokeWidth={1.75} aria-hidden="true" />
                  </a>
                )}
              </div>
              <ReleaseNotesContent markdown={entry.notes} />
            </article>
          );
        })}
      </div>
    </section>
  );
}

function DownloadProgressCard({
  download,
  installAction,
}: {
  download: AppUpdateDownloadState;
  installAction?: AppUpdateInstallAction | null;
}) {
  const isDmg = installAction === 'open_dmg';
  const pct = typeof download.progress_percent === 'number'
    ? Math.max(0, Math.min(100, download.progress_percent))
    : undefined;
  const label =
    download.phase === 'downloading'
      ? `正在下载${isDmg ? '更新包' : '安装包'}${pct !== undefined ? `（${pct}%）` : '…'}`
      : download.phase === 'verifying'
        ? '正在校验 SHA-256 完整性…'
        : download.phase === 'ready'
          ? '下载完成，SHA-256 校验通过'
          : download.phase === 'installing'
            ? isDmg
              ? '正在打开磁盘映像，请将 PrismLab 拖入“应用程序”文件夹完成升级'
              : '已启动安装程序，请按向导完成覆盖升级'
            : '应用内下载失败';

  return (
    <div className="app-update-progress-card" role="status">
      <div className="app-update-progress-head">
        <span className="app-update-progress-status">
          {download.phase === 'ready' || download.phase === 'installing' ? (
            <ShieldCheck size={14} strokeWidth={1.75} aria-hidden="true" />
          ) : (
            <RefreshCw size={13} strokeWidth={1.75} className="spin" aria-hidden="true" />
          )}
          <span>{label}</span>
        </span>
        <span className="app-update-progress-bytes">
          {download.total_bytes
            ? `${formatBytes(download.downloaded_bytes)} / ${formatBytes(download.total_bytes)}`
            : formatBytes(download.downloaded_bytes)}
        </span>
      </div>
      {(download.phase === 'downloading' || download.phase === 'verifying') && (
        <progress
          className="app-update-progress"
          max={100}
          value={pct}
          aria-label={isDmg ? '更新包下载进度' : '更新安装包下载进度'}
        />
      )}
      {download.verified_sha256 && (
        <div className="app-update-sha-row">
          <span>SHA-256: {download.verified_sha256.slice(0, 16)}…{download.verified_sha256.slice(-8)}</span>
        </div>
      )}
    </div>
  );
}

function AppUpdateModal({
  api,
  connected,
}: {
  api?: AppUpdateApi | null;
  connected: boolean;
}) {
  const labActive = useLabActivity();
  const snapshot = useAppUpdateState();
  const { view, checking, downloading, downloadError, downloadOpened, modalOpen } = snapshot;

  const activeApi = resolveActiveApi(api);
  const downloadState = view?.download;
  const isActivelyDownloading =
    downloadState?.phase === 'downloading' || downloadState?.phase === 'verifying';

  useEffect(() => {
    if (!labActive || !modalOpen || !isActivelyDownloading || typeof activeApi?.appUpdate !== 'function') {
      return;
    }
    let cancelled = false;
    const poll = async () => {
      try {
        const next = await activeApi.appUpdate!();
        if (cancelled) return;
        patchState({
          view: next,
          downloadError: next.download?.phase === 'error' ? (next.download.error ?? '下载失败') : null,
        });
      } catch {
        // Keep polling transiently while local service streams download chunks.
      }
    };
    const timer = window.setInterval(() => {
      void poll();
    }, APP_UPDATE_DOWNLOAD_POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [labActive, modalOpen, isActivelyDownloading, activeApi]);

  if (!modalOpen) return null;

  const canCheck = connected && typeof activeApi?.checkAppUpdate === 'function';
  const canDownload = connected && typeof activeApi?.openAppUpdateDownload === 'function';
  const canInAppInstall =
    connected &&
    Boolean(view?.can_in_app_install) &&
    typeof activeApi?.downloadAppUpdate === 'function' &&
    typeof activeApi?.installAppUpdate === 'function';
  const isDmgInstall = view?.install_action === 'open_dmg';
  const currentTag = formatVersionTag(view?.current_version);
  const latestTag = formatVersionTag(view?.latest_version);
  const releaseDate = formatReleaseDate(view?.release_date);
  const checkedTime = formatCheckedTime(view?.checked_at_ms);
  const releasePageUrl = safeExternalUrl(view?.release_page_url);
  const manualDownloadUrl = safeExternalUrl(view?.download_url) ?? releasePageUrl;
  const status: AppUpdateStatus = view?.status ?? (checking ? 'checking' : 'idle');
  const changelogEntries = view?.changelog ?? [];
  const effectiveDownloadError =
    downloadError || (downloadState?.phase === 'error' ? downloadState.error : null);

  const handleManualCheck = () => {
    if (!canCheck || checking) return;
    void checkAppUpdateNow(activeApi, { quiet: false });
  };

  const handleDownload = () => {
    if (!canDownload || downloading) return;
    void openAppUpdateDownloadNow(activeApi);
  };

  const handleInAppDownload = () => {
    if (!canInAppInstall || downloading || isActivelyDownloading) return;
    void startAppUpdateDownloadNow(activeApi);
  };

  const handleInstallNow = () => {
    if (!canInAppInstall || downloading) return;
    void installAppUpdateNow(activeApi);
  };

  return (
    <Modal
      title="应用更新"
      subtitle={
        status === 'available' && latestTag
          ? `PrismLab ${latestTag} 可下载`
          : currentTag
            ? `PrismLab ${currentTag}`
            : undefined
      }
      onClose={closeAppUpdateModal}
      trackWork={false}
      className="app-update-modal"
    >
      <div className="modal-body app-update-modal-body">
        {(currentTag || latestTag || checkedTime || releaseDate) && (
          <div className="app-update-version-bar">
            <div className="app-update-version-group">
              {currentTag && (
                <span className="app-update-version-pill">当前 {currentTag}</span>
              )}
              {status === 'available' && latestTag && (
                <>
                  <ArrowRight size={12} strokeWidth={1.75} className="app-update-version-arrow" aria-hidden="true" />
                  <span className="app-update-version-pill is-latest">最新 {latestTag}</span>
                </>
              )}
            </div>
            {status === 'available' && releaseDate ? (
              <span className="app-update-meta-date">发布于 {releaseDate}</span>
            ) : checkedTime ? (
              <span className="app-update-meta-date">检查于 {checkedTime}</span>
            ) : null}
          </div>
        )}

        {checking && !view ? (
          <InlineLoading>正在检查更新…</InlineLoading>
        ) : status === 'available' ? (
          <>
            <section className="app-update-notes-card" aria-label="更新内容">
              <header className="app-update-notes-header">
                <span>更新内容</span>
                {releasePageUrl && (
                  <a
                    href={releasePageUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="app-update-release-link"
                  >
                    <span>发布说明</span>
                    <ExternalLink size={12} strokeWidth={1.75} aria-hidden="true" />
                  </a>
                )}
              </header>
              <div className="app-update-notes-body">
                <ReleaseNotesContent markdown={view?.release_notes} />
              </div>
            </section>

            {downloadState && downloadState.phase !== 'idle' && downloadState.phase !== 'error' && (
              <DownloadProgressCard download={downloadState} installAction={view?.install_action} />
            )}

            {downloadOpened && (
              <Notice compact tone="success" role="status">
                {view?.install_action === 'open_dmg'
                  ? '已打开下载页面，下载磁盘映像后将 PrismLab 拖入“应用程序”文件夹即可升级。'
                  : view?.install_action === 'run_installer'
                    ? '已打开下载页面，下载后运行安装包即可升级。'
                    : '已打开下载页面，下载对应版本后即可安装或替换升级。'}
              </Notice>
            )}

            {effectiveDownloadError && (
              <Notice compact tone="error" role="alert">
                <p>{effectiveDownloadError}</p>
                {manualDownloadUrl && (
                  <p className="app-update-fallback-url">
                    <a
                      href={manualDownloadUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="app-update-release-link app-update-fallback-link"
                    >
                      <span>{manualDownloadUrl}</span>
                      <ExternalLink size={12} strokeWidth={1.75} aria-hidden="true" />
                    </a>
                  </p>
                )}
              </Notice>
            )}
          </>
        ) : status === 'up_to_date' ? (
          <>
            <div className="app-update-state-card is-success" role="status">
              <span className="app-update-state-icon is-success" aria-hidden="true">
                <CheckCircle2 size={20} strokeWidth={1.75} />
              </span>
              <div className="app-update-state-copy">
                <h3>{currentTag ? `已是最新版本（${currentTag}）` : '已是最新版本'}</h3>
                <p>当前无需升级。</p>
              </div>
            </div>
            <ChangelogHistoryCard
              entries={changelogEntries}
              currentVersion={view?.current_version}
              releasePageUrl={releasePageUrl}
            />
          </>
        ) : status === 'unconfigured' ? (
          <div className="app-update-state-card is-neutral" role="status">
            <span className="app-update-state-icon is-neutral" aria-hidden="true">
              <Info size={20} strokeWidth={1.75} />
            </span>
            <div className="app-update-state-copy">
              <h3>{currentTag ? `当前版本 ${currentTag}` : '更新源未配置'}</h3>
              <p>
                未配置更新源（<code className="app-update-inline-code">{view?.manifest_url || '未设置'}</code>），设置{' '}
                <code className="app-update-inline-code">PRISMLAB_UPDATE_MANIFEST_URL</code> 后自动检查。
              </p>
            </div>
          </div>
        ) : status === 'error' ? (
          <>
            <div className="app-update-state-card is-warning" role="alert">
              <span className="app-update-state-icon is-warning" aria-hidden="true">
                <AlertTriangle size={20} strokeWidth={1.75} />
              </span>
              <div className="app-update-state-copy">
                <h3>检查更新失败</h3>
                <p>{view?.error?.trim() || '请检查网络后重试'}</p>
              </div>
            </div>
            <ChangelogHistoryCard
              entries={changelogEntries}
              currentVersion={view?.current_version}
              releasePageUrl={releasePageUrl}
            />
          </>
        ) : (
          <>
            <div className="app-update-state-card is-neutral" role="status">
              <span className="app-update-state-icon is-neutral" aria-hidden="true">
                <RefreshCw size={18} strokeWidth={1.75} className={checking ? 'spin' : undefined} />
              </span>
              <div className="app-update-state-copy">
                <h3>{currentTag ? `当前版本 ${currentTag}` : '检查更新'}</h3>
                <p>{connected ? '尚未检查更新' : '本地服务未连接'}</p>
              </div>
            </div>
            <ChangelogHistoryCard
              entries={changelogEntries}
              currentVersion={view?.current_version}
              releasePageUrl={releasePageUrl}
            />
          </>
        )}
      </div>

      <ModalFooter className="app-update-modal-footer">
        {status === 'available' ? (
          <>
            <Button
              size="sm"
              variant="quiet"
              className="app-update-footer-recheck"
              icon={<RefreshCw size={14} strokeWidth={1.75} />}
              busy={checking}
              disabled={checking || !canCheck || isActivelyDownloading}
              onClick={handleManualCheck}
            >
              重新检查
            </Button>
            {canInAppInstall ? (
              <>
                {canDownload && (
                  <Button
                    size="sm"
                    variant="quiet"
                    disabled={downloading}
                    onClick={handleDownload}
                  >
                    浏览器下载
                  </Button>
                )}
                <Button size="sm" variant="secondary" onClick={closeAppUpdateModal}>
                  稍后
                </Button>
                {downloadState?.phase === 'ready' ? (
                  <Button
                    size="sm"
                    variant="primary"
                    icon={<ShieldCheck size={14} strokeWidth={1.75} />}
                    busy={downloading}
                    disabled={downloading}
                    onClick={handleInstallNow}
                    data-autofocus
                  >
                    {isDmgInstall ? '打开磁盘映像' : '立即安装'}
                  </Button>
                ) : downloadState?.phase === 'installing' ? (
                  <Button size="sm" variant="primary" disabled>
                    {isDmgInstall ? '正在打开磁盘映像…' : '已启动安装程序'}
                  </Button>
                ) : (
                  <Button
                    size="sm"
                    variant="primary"
                    icon={<Download size={14} strokeWidth={1.75} />}
                    busy={downloading || isActivelyDownloading}
                    disabled={downloading || isActivelyDownloading}
                    onClick={handleInAppDownload}
                    data-autofocus
                  >
                    {downloadState?.phase === 'verifying'
                      ? '校验中…'
                      : isActivelyDownloading
                        ? '下载中…'
                        : isDmgInstall
                          ? '下载更新包'
                          : '下载并安装'}
                  </Button>
                )}
              </>
            ) : (
              <>
                <Button size="sm" variant="secondary" onClick={closeAppUpdateModal}>
                  稍后
                </Button>
                <Button
                  size="sm"
                  variant="primary"
                  icon={<Download size={14} strokeWidth={1.75} />}
                  busy={downloading}
                  disabled={downloading || !canDownload}
                  onClick={handleDownload}
                  data-autofocus
                >
                  下载更新
                </Button>
              </>
            )}
          </>
        ) : status === 'error' ? (
          <>
            <span className="app-update-footer-links">
              <a
                href={OFFICIAL_WEBSITE_URL}
                target="_blank"
                rel="noopener noreferrer"
                className="app-update-release-link"
              >
                <span>官网</span>
                <ExternalLink size={11} strokeWidth={1.75} aria-hidden="true" />
              </a>
            </span>
            <Button size="sm" variant="quiet" onClick={closeAppUpdateModal}>
              关闭
            </Button>
            <Button
              size="sm"
              variant="primary"
              icon={<RefreshCw size={14} strokeWidth={1.75} />}
              busy={checking}
              disabled={checking || !canCheck}
              onClick={handleManualCheck}
              data-autofocus
            >
              重试
            </Button>
          </>
        ) : (
          <>
            <span className="app-update-footer-links">
              <a
                href={OFFICIAL_WEBSITE_URL}
                target="_blank"
                rel="noopener noreferrer"
                className="app-update-release-link"
              >
                <span>官网</span>
                <ExternalLink size={11} strokeWidth={1.75} aria-hidden="true" />
              </a>
            </span>
            <Button size="sm" variant="quiet" onClick={closeAppUpdateModal}>
              关闭
            </Button>
            <Button
              size="sm"
              variant="secondary"
              icon={<RefreshCw size={14} strokeWidth={1.75} />}
              busy={checking}
              disabled={checking || !canCheck}
              onClick={handleManualCheck}
              data-autofocus
            >
              重新检查
            </Button>
          </>
        )}
      </ModalFooter>
    </Modal>
  );
}

export interface AppUpdateControlProps {
  api?: AppUpdateApi | null;
  connected?: boolean;
  collapsed?: boolean;
  disabled?: boolean;
  hintSide?: 'top' | 'right' | 'bottom' | 'left';
  initialCheckDelayMs?: number;
  checkIntervalMs?: number;
}

/**
 * T3 Code-style bottom-left update icon button + quiet automatic update checker + Release Notes modal.
 * Always rendered as a crisp 32×32 icon button matching the sidebar bottom bar, with a rich Hint
 * tooltip on hover/focus and an accent pill + badge dot when a new release is detected.
 */
export function AppUpdateControl({
  api = null,
  connected = false,
  collapsed = false,
  disabled = false,
  hintSide,
  initialCheckDelayMs = APP_UPDATE_INITIAL_DELAY_MS,
  checkIntervalMs = APP_UPDATE_CHECK_INTERVAL_MS,
}: AppUpdateControlProps) {
  const labActive = useLabActivity();
  const snapshot = useAppUpdateState();

  // Register this control as the active modal host and sync api/connection state.
  useEffect(() => {
    patchState({ modalHostCount: state.modalHostCount + 1 });
    return () => {
      patchState({ modalHostCount: Math.max(0, state.modalHostCount - 1) });
    };
  }, []);

  useEffect(() => {
    patchState({ api: api ?? null, connected });
  }, [api, connected]);

  // Quiet background check after idle delay + 6-hour periodic re-check while connected.
  useEffect(() => {
    if (!labActive || !connected || !api || typeof api.checkAppUpdate !== 'function') return;

    const controller = new AbortController();
    let intervalId: number | null = null;
    const lastCheckedAt = autoCheckTimestamps.get(api);
    const delayMs =
      lastCheckedAt !== undefined
        ? Math.max(1000, checkIntervalMs - (Date.now() - lastCheckedAt))
        : Math.max(0, initialCheckDelayMs);

    const timeoutId = window.setTimeout(() => {
      if (controller.signal.aborted) return;
      void checkAppUpdateNow(api, { quiet: true, signal: controller.signal });
      intervalId = window.setInterval(() => {
        if (controller.signal.aborted) return;
        void checkAppUpdateNow(api, { quiet: true, signal: controller.signal });
      }, checkIntervalMs);
    }, delayMs);

    return () => {
      controller.abort();
      window.clearTimeout(timeoutId);
      if (intervalId !== null) window.clearInterval(intervalId);
    };
  }, [labActive, api, connected, initialCheckDelayMs, checkIntervalMs]);

  const { view, checking, modalOpen } = snapshot;
  const isAvailable = view?.status === 'available';
  const effectiveState: AppUpdateStatus = isAvailable
    ? 'available'
    : checking
      ? 'checking'
      : (view?.status ?? 'idle');

  const currentTag = formatVersionTag(view?.current_version);
  const latestTag = formatVersionTag(view?.latest_version);

  const accessibleLabel = isAvailable
    ? latestTag
      ? `发现新版本 ${latestTag}`
      : '发现新版本'
    : currentTag
      ? `检查更新（${currentTag}）`
      : '检查更新';

  const hintLabel = isAvailable
    ? latestTag
      ? `发现新版本 ${latestTag}`
      : '发现新版本'
    : checking
      ? '检查更新中'
      : view?.status === 'up_to_date' && currentTag
        ? `已是最新（${currentTag}）`
        : view?.status === 'error'
          ? '检查更新失败'
          : currentTag
            ? `检查更新（${currentTag}）`
            : '检查更新';

  const resolvedHintSide = hintSide ?? (collapsed ? 'right' : 'top');

  const handleTriggerClick = () => {
    openAppUpdateModal();
    if ((!view || view.status === 'idle') && connected && api && typeof api.checkAppUpdate === 'function') {
      void checkAppUpdateNow(api, { quiet: false });
    }
  };

  return (
    <>
      <Hint side={resolvedHintSide} label={hintLabel}>
        <button
          type="button"
          className={`app-update-trigger wts-bottom-icon-btn${isAvailable ? ' is-available' : ' is-quiet'}${checking && !isAvailable ? ' is-checking' : ''}${collapsed ? ' is-collapsed' : ''}`}
          data-update-state={effectiveState}
          data-modal-open={modalOpen ? 'true' : undefined}
          aria-label={accessibleLabel}
          aria-haspopup="dialog"
          aria-expanded={modalOpen}
          disabled={disabled}
          onClick={handleTriggerClick}
        >
          {isAvailable ? (
            <>
              <ArrowUpCircle size={16} strokeWidth={1.75} aria-hidden="true" />
              <span className="app-update-dot" aria-hidden="true" />
            </>
          ) : (
            <RefreshCw size={16} strokeWidth={1.75} className={checking ? 'spin' : undefined} aria-hidden="true" />
          )}
        </button>
      </Hint>
      <AppUpdateModal api={api} connected={connected} />
    </>
  );
}

export interface AppUpdateSettingsRowProps {
  api?: AppUpdateApi | null;
  connected?: boolean;
  disabled?: boolean;
  onVersionTap?: () => void;
}

/**
 * Compact `应用更新` row embedded inside `设置 → 窗口与服务` (`AppPreferences` `system` tab).
 * Shares state with `AppUpdateControl` without issuing unexpected background fetches.
 */
export function AppUpdateSettingsRow({
  api,
  connected,
  disabled = false,
  onVersionTap,
}: AppUpdateSettingsRowProps) {
  const snapshot = useAppUpdateState();
  const effectiveConnected = connected ?? snapshot.connected;
  const activeApi = resolveActiveApi(api);
  const canCheck = effectiveConnected && typeof activeApi?.checkAppUpdate === 'function';
  const { view, checking, modalHostCount } = snapshot;

  const isAvailable = view?.status === 'available';
  const currentTag = formatVersionTag(view?.current_version);
  const latestTag = formatVersionTag(view?.latest_version);

  const badgeLabel = isAvailable
    ? latestTag
      ? `新版本 ${latestTag}`
      : '有可用更新'
    : currentTag || null;

  const description = isAvailable
    ? `有新版本 ${latestTag || ''}（当前 ${currentTag || '未知'}）`
    : view?.status === 'up_to_date'
      ? `已是最新版本（${currentTag || '最新'}）`
      : view?.status === 'unconfigured'
        ? `当前 ${currentTag || '本地构建'} · 更新源未配置`
        : view?.status === 'error'
          ? `检查失败：${view.error || '请稍后重试'}`
          : currentTag
            ? `当前版本 ${currentTag}`
            : '检查应用更新';

  const handleCheck = () => {
    if (disabled || checking || !canCheck) return;
    void checkAppUpdateNow(activeApi, { quiet: false });
  };

  const handleOpenDetails = () => {
    if (disabled) return;
    openAppUpdateModal();
    if ((!view || view.status === 'idle') && canCheck) {
      void checkAppUpdateNow(activeApi, { quiet: false });
    }
  };

  return (
    <>
      <div className="preference-row" data-setting-id="app-update" tabIndex={-1}>
        <div className="preference-row-lead">
          <span className="pref-row-icon" data-tint="blue" aria-hidden="true">
            <ArrowUpCircle size={14} strokeWidth={1.75} />
          </span>
          <div className="preference-label">
            <div className="preference-title-row">
              <h3 id="preference-app-update">应用更新</h3>
              {badgeLabel && (
                onVersionTap ? (
                  <button
                    type="button"
                    className="setting-badge dev-mode-version-trigger"
                    data-badge={isAvailable ? 'custom' : 'default'}
                    aria-label={`当前版本号 ${badgeLabel}`}
                    onClick={onVersionTap}
                  >
                    {badgeLabel}
                  </button>
                ) : (
                  <span className="setting-badge" data-badge={isAvailable ? 'custom' : 'default'}>
                    {badgeLabel}
                  </span>
                )
              )}
            </div>
            <p>{description}</p>
          </div>
        </div>
        <div className="preference-control button-row">
          {isAvailable ? (
            <>
              <Button
                size="sm"
                variant="primary"
                icon={<ArrowUpCircle size={14} strokeWidth={1.75} />}
                disabled={disabled}
                onClick={handleOpenDetails}
              >
                查看更新
              </Button>
              <Button
                size="sm"
                variant="secondary"
                icon={<RefreshCw size={14} strokeWidth={1.75} />}
                busy={checking}
                disabled={disabled || checking || !canCheck}
                onClick={handleCheck}
              >
                重新检查
              </Button>
            </>
          ) : (
            <>
              {view && (view.status === 'unconfigured' || view.status === 'error' || view.status === 'up_to_date') && (
                <Button size="sm" variant="quiet" disabled={disabled} onClick={handleOpenDetails}>
                  查看详情
                </Button>
              )}
              <Button
                size="sm"
                variant="secondary"
                icon={<RefreshCw size={14} strokeWidth={1.75} />}
                busy={checking}
                disabled={disabled || checking || !canCheck}
                onClick={handleCheck}
              >
                {checking ? '检查中…' : '检查更新'}
              </Button>
            </>
          )}
        </div>
      </div>
      {modalHostCount === 0 && (
        <AppUpdateModal api={activeApi} connected={effectiveConnected} />
      )}
    </>
  );
}

export default AppUpdateControl;
