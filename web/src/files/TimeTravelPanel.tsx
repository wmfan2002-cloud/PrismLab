import { useRef, useState } from 'react';
import { AlertTriangle, Check, History, ShieldCheck, X } from 'lucide-react';
import { ErrorDetail, errorDetail } from '../ui';

/**
 * Non-Git workspace time travel (E4-1b / F6).
 *
 * DTO note: these camelCase view types mirror
 * `crates/prismlab-collaboration/src/time_travel.rs` (`TimeTravelEntry`, `RestorePreview`,
 * `RestoreRequest`, `RestoreReceipt`), whose serde fields are snake_case on the wire.
 * Use the exported `fromRust*` / `toRustRestoreRequestPayload` mappers at the HTTP boundary;
 * `TimeTravelEntry.files` (the per-file digest map) stays out of the timeline view because
 * the list only needs counts and skip facts.
 */
export type SnapshotTrigger = 'manual' | 'auto_pre_turn' | 'pre_restore_backup';

export type TimeTravelEntry = {
  id: string;
  revision: number;
  conversationId: string;
  turnId: string;
  label: string;
  createdAtMs: number;
  fileCount: number;
  totalBytes: number;
  skippedCount: number;
  skippedPaths: string[];
  isPreRestoreBackup: boolean;
  /** How this snapshot was created; optional for legacy entries/callers. */
  trigger?: SnapshotTrigger;
};

/** Wire DTO matching `prismlab_collaboration::time_travel::TimeTravelEntry`. */
export type RustTimeTravelEntryPayload = {
  id: string;
  revision: number;
  conversation_id: string;
  turn_id: string;
  label: string;
  created_at_ms: number;
  file_count: number;
  total_bytes: number;
  skipped_count: number;
  skipped_paths: string[];
  is_pre_restore_backup: boolean;
  trigger?: SnapshotTrigger;
};

/** Live workspace compared against one historical snapshot; nothing is written. */
export type RestorePreview = {
  targetSnapshotId: string;
  targetRevision: number;
  currentRevision: number;
  /** Existing files whose contents differ from the target snapshot. */
  toRestore: string[];
  /** Target files missing from the live workspace. */
  toCreate: string[];
  /** Live files absent from the target snapshot; removed only when explicitly opted in. */
  toDelete: string[];
  unchangedCount: number;
  /** Live paths that could not be compared safely (links, limits). Any target overlap rejects restore. */
  skippedPaths: string[];
  concurrentActivityWarning: string | null;
  /** Optional SHA-256 fingerprint of the live workspace at preview time; bound into restore to reject mid-flight edits. */
  workspaceFingerprint?: string;
};

/** Wire DTO matching `prismlab_collaboration::time_travel::RestorePreview`. */
export type RustRestorePreviewPayload = {
  target_snapshot_id: string;
  target_revision: number;
  current_revision: number;
  to_restore: string[];
  to_create: string[];
  to_delete: string[];
  unchanged_count: number;
  skipped_paths: string[];
  concurrent_activity_warning: string | null;
  workspace_fingerprint?: string;
};

export type RestoreRequest = {
  targetSnapshotId: string;
  expectedRevision: number;
  activeOtherConversations: readonly string[];
  allowWithActiveConversations: boolean;
  deleteExtraFiles: boolean;
  expectedWorkspaceFingerprint?: string;
};

/** Wire DTO matching `prismlab_collaboration::time_travel::RestoreRequest`. */
export type RustRestoreRequestPayload = {
  target_snapshot_id: string;
  expected_revision: number;
  active_other_conversations: string[];
  allow_with_active_conversations: boolean;
  delete_extra_files: boolean;
  expected_workspace_fingerprint?: string;
};

export type RestoreReceipt = {
  backupSnapshotId: string;
  restoredFiles: string[];
  createdFiles: string[];
  deletedFiles: string[];
  newRevision: number;
};

/** Wire DTO matching `prismlab_collaboration::time_travel::RestoreReceipt`. */
export type RustRestoreReceiptPayload = {
  backup_snapshot_id: string;
  restored_files: string[];
  created_files: string[];
  deleted_files: string[];
  new_revision: number;
};

export function resolveSnapshotTrigger(
  entry: Pick<TimeTravelEntry, 'isPreRestoreBackup' | 'trigger'>,
): SnapshotTrigger {
  if (entry.isPreRestoreBackup || entry.trigger === 'pre_restore_backup') {
    return 'pre_restore_backup';
  }
  if (entry.trigger === 'auto_pre_turn') {
    return 'auto_pre_turn';
  }
  return 'manual';
}

export function fromRustTimeTravelEntry(payload: RustTimeTravelEntryPayload): TimeTravelEntry {
  const trigger: SnapshotTrigger = payload.is_pre_restore_backup || payload.trigger === 'pre_restore_backup'
    ? 'pre_restore_backup'
    : payload.trigger === 'auto_pre_turn'
      ? 'auto_pre_turn'
      : 'manual';
  return {
    id: payload.id,
    revision: payload.revision,
    conversationId: payload.conversation_id,
    turnId: payload.turn_id,
    label: payload.label,
    createdAtMs: payload.created_at_ms,
    fileCount: payload.file_count,
    totalBytes: payload.total_bytes,
    skippedCount: payload.skipped_count,
    skippedPaths: [...payload.skipped_paths],
    isPreRestoreBackup: payload.is_pre_restore_backup,
    trigger,
  };
}

export function fromRustRestorePreview(payload: RustRestorePreviewPayload): RestorePreview {
  return {
    targetSnapshotId: payload.target_snapshot_id,
    targetRevision: payload.target_revision,
    currentRevision: payload.current_revision,
    toRestore: [...payload.to_restore],
    toCreate: [...payload.to_create],
    toDelete: [...payload.to_delete],
    unchangedCount: payload.unchanged_count,
    skippedPaths: [...payload.skipped_paths],
    concurrentActivityWarning: payload.concurrent_activity_warning,
    ...(payload.workspace_fingerprint ? { workspaceFingerprint: payload.workspace_fingerprint } : {}),
  };
}

export function toRustRestoreRequestPayload(request: RestoreRequest): RustRestoreRequestPayload {
  return {
    target_snapshot_id: request.targetSnapshotId,
    expected_revision: request.expectedRevision,
    active_other_conversations: [...request.activeOtherConversations],
    allow_with_active_conversations: request.allowWithActiveConversations,
    delete_extra_files: request.deleteExtraFiles,
    ...(request.expectedWorkspaceFingerprint
      ? { expected_workspace_fingerprint: request.expectedWorkspaceFingerprint }
      : {}),
  };
}

export function fromRustRestoreReceipt(payload: RustRestoreReceiptPayload): RestoreReceipt {
  return {
    backupSnapshotId: payload.backup_snapshot_id,
    restoredFiles: [...payload.restored_files],
    createdFiles: [...payload.created_files],
    deletedFiles: [...payload.deleted_files],
    newRevision: payload.new_revision,
  };
}

export type TimeTravelPanelProps = {
  entries: TimeTravelEntry[];
  /** Other conversations currently active in this shared workspace. */
  activeOtherConversations?: readonly string[];
  /** Reads the diff for one snapshot. Must not write anything. */
  onPreviewRestore: (snapshotId: string) => RestorePreview | Promise<RestorePreview>;
  /** Applies the restore behind an explicit, revision-locked request. */
  onApplyRestore: (request: RestoreRequest) => RestoreReceipt | Promise<RestoreReceipt>;
  onClose?: () => void;
};

export const BACKUP_NOTICE = '恢复会改写工作区文件，并先自动备份当前内容。';
export const ACTIVITY_ACK_LABEL = '我已知晓，仍要恢复';
export const DELETE_EXTRA_LABEL = '同时删除新增文件';
export const SKIPPED_PREVIEW_LIMIT = 5;

const SNAPSHOT_TRIGGER_LABELS: Record<SnapshotTrigger, string> = {
  auto_pre_turn: '自动快照',
  manual: '手动快照',
  pre_restore_backup: '恢复前备份',
};

type LoadPhase = 'idle' | 'loading' | 'ready' | 'error';

type LoadError = { conflict: boolean; detail: string };

function pad2(value: number): string {
  return value < 10 ? `0${value}` : String(value);
}

/** Deterministic local timestamp; no locale ICU dependency. */
export function formatSnapshotTime(ms: number): string {
  const date = new Date(ms);
  if (!Number.isFinite(ms) || Number.isNaN(date.getTime())) return '时间未知';
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

function snapshotDateTime(ms: number): string | undefined {
  const date = new Date(ms);
  return Number.isFinite(ms) && !Number.isNaN(date.getTime()) ? date.toISOString() : undefined;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${Math.round(value)} B` : `${value.toFixed(1)} ${units[unit]}`;
}

/** The backend rejects a stale `expected_revision`; surface that as a preview-and-retry action. */
export function isRevisionConflictError(error: unknown): boolean {
  if (typeof error === 'string') {
    return (/revision/i.test(error) && /conflict|changed|mismatch|expected/i.test(error))
      || /workspace[_\-\s]?changed/i.test(error);
  }
  if (!error || typeof error !== 'object') return false;
  const record = error as Record<string, unknown>;
  for (const key of ['code', 'kind', 'type', 'error'] as const) {
    const value = record[key];
    if (typeof value === 'string' && /revision[_\-\s]?conflict|workspace[_\-\s]?changed/i.test(value)) return true;
  }
  const message = record.message;
  return typeof message === 'string' && (
    (/revision/i.test(message) && /conflict|changed|mismatch|expected/i.test(message))
    || /workspace[_\-\s]?changed/i.test(message)
  );
}

function PathGroup(props: {
  tone: 'restore' | 'create' | 'delete';
  title: string;
  paths: string[];
}) {
  if (props.paths.length === 0) return null;
  return (
    <section className="tt-group" data-tone={props.tone}>
      <h4 className="tt-group-title">
        <span className="tt-group-dot" aria-hidden />
        {props.title}
        <span className="tt-group-count">{props.paths.length}</span>
      </h4>
      <ul className="tt-paths">
        {props.paths.map((path) => (
          <li className="tt-path" key={path}>
            {path}
          </li>
        ))}
      </ul>
    </section>
  );
}

export function TimeTravelPanel({
  entries,
  activeOtherConversations = [],
  onPreviewRestore,
  onApplyRestore,
  onClose,
}: TimeTravelPanelProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [phase, setPhase] = useState<LoadPhase>('idle');
  const [preview, setPreview] = useState<RestorePreview | null>(null);
  const [loadError, setLoadError] = useState<LoadError | null>(null);
  const [applyError, setApplyError] = useState<{ detail: string } | null>(null);
  const [applying, setApplying] = useState(false);
  const [acknowledged, setAcknowledged] = useState(false);
  const [deleteExtraFiles, setDeleteExtraFiles] = useState(false);
  const [skippedExpanded, setSkippedExpanded] = useState(false);
  const [applied, setApplied] = useState<{
    snapshotId: string;
    targetRevision: number;
    label: string;
    receipt: RestoreReceipt;
  } | null>(null);
  const requestToken = useRef(0);

  async function loadPreview(entry: TimeTravelEntry) {
    const token = requestToken.current + 1;
    requestToken.current = token;
    setSelectedId(entry.id);
    setPhase('loading');
    setPreview(null);
    setLoadError(null);
    setApplyError(null);
    setApplied(null);
    setAcknowledged(false);
    setDeleteExtraFiles(false);
    setSkippedExpanded(false);
    try {
      const next = await onPreviewRestore(entry.id);
      if (token !== requestToken.current) return;
      setPreview(next);
      setPhase('ready');
    } catch (cause) {
      if (token !== requestToken.current) return;
      setLoadError({
        conflict: isRevisionConflictError(cause),
        detail: errorDetail(cause),
      });
      setPhase('error');
    }
  }

  function closePreview() {
    requestToken.current += 1;
    setSelectedId(null);
    setPhase('idle');
    setPreview(null);
    setLoadError(null);
    setApplyError(null);
    setApplied(null);
    setAcknowledged(false);
    setDeleteExtraFiles(false);
    setSkippedExpanded(false);
  }

  async function applyRestore(entry: TimeTravelEntry, canApply: boolean) {
    if (!preview || !canApply || applying) return;
    const ackRequired = Boolean(preview.concurrentActivityWarning) || activeOtherConversations.length > 0;
    setApplying(true);
    setApplyError(null);
    try {
      const receipt = await onApplyRestore({
        targetSnapshotId: preview.targetSnapshotId,
        expectedRevision: preview.currentRevision,
        activeOtherConversations: [...activeOtherConversations],
        allowWithActiveConversations: ackRequired ? acknowledged : false,
        deleteExtraFiles,
        ...(preview.workspaceFingerprint ? { expectedWorkspaceFingerprint: preview.workspaceFingerprint } : {}),
      });
      setApplied({
        snapshotId: preview.targetSnapshotId,
        targetRevision: preview.targetRevision,
        label: entry.label,
        receipt,
      });
      setPreview(null);
      setPhase('idle');
      setAcknowledged(false);
      setDeleteExtraFiles(false);
      setSkippedExpanded(false);
    } catch (cause) {
      if (isRevisionConflictError(cause)) {
        setPreview(null);
        setPhase('error');
        setLoadError({
          conflict: true,
          detail: errorDetail(cause),
        });
      } else {
        setApplyError({ detail: errorDetail(cause) });
      }
    } finally {
      setApplying(false);
    }
  }

  const ordered = [...entries].sort((left, right) => right.revision - left.revision);

  return (
    <section className="tt-root" aria-label="快照">
      <header className="tt-header">
        <div className="tt-heading">
          <h2 className="tt-title">快照</h2>
        </div>
        {onClose ? (
          <button type="button" className="tt-icon-button" aria-label="关闭" onClick={onClose}>
            <X size={16} strokeWidth={1.75} aria-hidden />
          </button>
        ) : null}
      </header>

      {ordered.length === 0 ? (
        <div className="tt-empty">
          <span className="tt-empty-icon" aria-hidden="true">
            <History size={18} strokeWidth={1.75} />
          </span>
          <p className="tt-empty-title">还没有快照</p>
          <p className="tt-empty-text">非 Git 工作区会在文件有变化的轮次开始前自动快照。</p>
        </div>
      ) : (
        <div className="tt-body">
          <ol className="tt-timeline">
            {ordered.map((entry) => {
              const open = selectedId === entry.id;
              const loading = open && phase === 'loading';
              const entryPreview = open && phase === 'ready' ? preview : null;
              const receiptHere = applied && applied.snapshotId === entry.id && phase !== 'ready' ? applied : null;
              const ackRequired = Boolean(entryPreview?.concurrentActivityWarning) || activeOtherConversations.length > 0;
              const canApply = Boolean(entryPreview) && !applying && (!ackRequired || acknowledged);
              const changedCount = entryPreview
                ? entryPreview.toRestore.length + entryPreview.toCreate.length + entryPreview.toDelete.length
                : 0;
              const trigger = resolveSnapshotTrigger(entry);
              const triggerLabel = SNAPSHOT_TRIGGER_LABELS[trigger];
              return (
                <li
                  className="tt-entry"
                  key={entry.id}
                  data-selected={open ? 'true' : undefined}
                  data-backup={trigger === 'pre_restore_backup' ? 'true' : undefined}
                  data-trigger={trigger}
                >
                  <div className="tt-entry-head">
                    <div className="tt-entry-text">
                      <div className="tt-entry-row">
                        <span className="tt-rev">r{entry.revision}</span>
                        <span className="tt-entry-label" title={entry.label}>
                          {entry.label}
                        </span>
                      </div>
                      <div className="tt-entry-meta">
                        <span className="tt-trigger-badge" data-trigger={trigger}>
                          {triggerLabel}
                        </span>
                        <time dateTime={snapshotDateTime(entry.createdAtMs)}>{formatSnapshotTime(entry.createdAtMs)}</time>
                        <span className="tt-meta-divider" aria-hidden>
                          ·
                        </span>
                        <span title={formatBytes(entry.totalBytes)}>{entry.fileCount} 个文件</span>
                        {entry.skippedCount > 0 ? (
                          <span
                            className="tt-skip-note"
                            title={entry.skippedPaths.slice(0, 8).join('\n') + (entry.skippedPaths.length > 8 ? '\n…' : '')}
                          >
                            跳过 {entry.skippedCount} 个
                          </span>
                        ) : null}
                      </div>
                    </div>
                    <button
                      type="button"
                      className="tt-action"
                      aria-expanded={open}
                      disabled={loading}
                      onClick={() => void loadPreview(entry)}
                    >
                      {loading ? '读取差异…' : '预览差异'}
                    </button>
                  </div>

                  {open && phase === 'loading' ? (
                    <div className="tt-detail">
                      <p className="tt-loading">正在读取差异…</p>
                    </div>
                  ) : null}

                  {open && phase === 'error' && loadError ? (
                    <div className="tt-detail" role="region" aria-label={`r${entry.revision} 的差异预览`}>
                      <div className="tt-error" data-conflict={loadError.conflict ? 'true' : undefined} role="alert">
                        <p className="tt-error-head">
                          <AlertTriangle size={12} strokeWidth={1.75} aria-hidden />
                          {loadError.conflict ? '工作区已变化，请重新预览。' : '差异没有载入，请重试。'}
                        </p>
                        <ErrorDetail text={loadError.detail} />
                        <button type="button" className="tt-action" onClick={() => void loadPreview(entry)}>
                          重新预览
                        </button>
                      </div>
                    </div>
                  ) : null}

                  {entryPreview ? (
                    <div className="tt-detail" role="region" aria-label={`r${entry.revision} 的差异预览`}>
                      <div className="tt-preview">
                        <div className="tt-preview-head">
                          <div className="tt-preview-title-row">
                            <h3 className="tt-preview-title">恢复到 r{entryPreview.targetRevision}</h3>
                            <div className="tt-diff-badges" aria-label="差异变更统计">
                              <span
                                className="tt-diff-badge"
                                data-kind="create"
                                data-nonzero={entryPreview.toCreate.length > 0 ? 'true' : undefined}
                                title={`补回 ${entryPreview.toCreate.length}`}
                              >
                                +{entryPreview.toCreate.length}
                              </span>
                              <span
                                className="tt-diff-badge"
                                data-kind="restore"
                                data-nonzero={entryPreview.toRestore.length > 0 ? 'true' : undefined}
                                title={`覆盖 ${entryPreview.toRestore.length}`}
                              >
                                ~{entryPreview.toRestore.length}
                              </span>
                              <span
                                className="tt-diff-badge"
                                data-kind="delete"
                                data-nonzero={entryPreview.toDelete.length > 0 ? 'true' : undefined}
                                data-removing={deleteExtraFiles && entryPreview.toDelete.length > 0 ? 'true' : undefined}
                                title={`${deleteExtraFiles ? '删除' : '新增'} ${entryPreview.toDelete.length}`}
                              >
                                -{entryPreview.toDelete.length}
                              </span>
                            </div>
                          </div>
                          <p className="tt-preview-sub">
                            当前版本 r{entryPreview.currentRevision}
                          </p>
                        </div>

                        <dl className="tt-stats">
                          <div data-stat="restore" data-nonzero={entryPreview.toRestore.length > 0 ? 'true' : undefined}>
                            <dt>覆盖</dt>
                            <dd>{entryPreview.toRestore.length}</dd>
                          </div>
                          <div data-stat="create" data-nonzero={entryPreview.toCreate.length > 0 ? 'true' : undefined}>
                            <dt>补回</dt>
                            <dd>{entryPreview.toCreate.length}</dd>
                          </div>
                          <div data-stat="delete" data-nonzero={entryPreview.toDelete.length > 0 ? 'true' : undefined}>
                            <dt>新增</dt>
                            <dd>{entryPreview.toDelete.length}</dd>
                          </div>
                          <div data-stat="unchanged">
                            <dt>未变化</dt>
                            <dd>{entryPreview.unchangedCount}</dd>
                          </div>
                        </dl>

                        {changedCount === 0 ? (
                          <p className="tt-note">工作区与快照一致，无需恢复。</p>
                        ) : null}

                        <PathGroup tone="restore" title="覆盖" paths={entryPreview.toRestore} />
                        <PathGroup tone="create" title="补回" paths={entryPreview.toCreate} />
                        <PathGroup
                          tone="delete"
                          title={deleteExtraFiles ? '新增（删除）' : '新增（保留）'}
                          paths={entryPreview.toDelete}
                        />

                        {entryPreview.skippedPaths.length > 0 ? (() => {
                          const totalSkipped = entryPreview.skippedPaths.length;
                          const canCollapseSkipped = totalSkipped > SKIPPED_PREVIEW_LIMIT;
                          const visibleSkipped = skippedExpanded
                            ? entryPreview.skippedPaths
                            : entryPreview.skippedPaths.slice(0, SKIPPED_PREVIEW_LIMIT);
                          const remainingSkipped = totalSkipped - visibleSkipped.length;
                          return (
                            <section className="tt-skipped" data-tone="warning" aria-label="跳过的路径">
                              <p className="tt-skipped-head">
                                <AlertTriangle size={12} strokeWidth={1.75} aria-hidden />
                                <span>{totalSkipped} 个路径无法比较，已跳过。</span>
                              </p>
                              <p className="tt-skipped-text">与下列路径重叠时，整次恢复会被拒绝。</p>
                              <ul className="tt-paths tt-skipped-paths">
                                {visibleSkipped.map((path) => (
                                  <li className="tt-path" key={path} title={path}>
                                    {path}
                                  </li>
                                ))}
                              </ul>
                              {canCollapseSkipped ? (
                                <button
                                  type="button"
                                  className="tt-action tt-action--quiet tt-skipped-toggle"
                                  aria-expanded={skippedExpanded}
                                  onClick={() => setSkippedExpanded((value) => !value)}
                                >
                                  {skippedExpanded ? '收起' : `展开其余 ${remainingSkipped} 个`}
                                </button>
                              ) : null}
                            </section>
                          );
                        })() : null}

                        <div
                          className="tt-confirm-panel"
                          data-destructive={deleteExtraFiles && entryPreview.toDelete.length > 0 ? 'true' : undefined}
                        >
                          {ackRequired ? (
                            <div className="tt-warning" data-tone="warning">
                              <p className="tt-warning-head">
                                <AlertTriangle size={12} strokeWidth={1.75} aria-hidden />
                                {entryPreview?.concurrentActivityWarning ??
                                  `有 ${activeOtherConversations.length} 个其他对话正在运行，恢复可能覆盖它们正在写入的文件。`}
                              </p>
                              {activeOtherConversations.length > 0 ? (
                                <p className="tt-warning-active">活动对话：{activeOtherConversations.join('、')}</p>
                              ) : null}
                              <label className="tt-check">
                                <input
                                  type="checkbox"
                                  checked={acknowledged}
                                  onChange={(event) => setAcknowledged(event.target.checked)}
                                />
                                <span>{ACTIVITY_ACK_LABEL}</span>
                              </label>
                            </div>
                          ) : null}

                          <label className="tt-check">
                            <input
                              type="checkbox"
                              checked={deleteExtraFiles}
                              disabled={entryPreview.toDelete.length === 0}
                              onChange={(event) => setDeleteExtraFiles(event.target.checked)}
                            />
                            <span>{DELETE_EXTRA_LABEL}</span>
                          </label>

                          <p className="tt-backup-notice">
                            <ShieldCheck size={12} strokeWidth={1.75} aria-hidden />
                            <span>{BACKUP_NOTICE}</span>
                          </p>

                          {applyError ? (
                            <div className="tt-error" role="alert">
                              <p className="tt-error-head">
                                <AlertTriangle size={12} strokeWidth={1.75} aria-hidden />
                                恢复失败，请重试。
                              </p>
                              <ErrorDetail text={applyError.detail} />
                            </div>
                          ) : null}

                          <div className="tt-actions">
                            <button type="button" className="tt-action tt-action--quiet" onClick={closePreview}>
                              取消预览
                            </button>
                            <button
                              type="button"
                              className="tt-action tt-action--primary"
                              data-destructive={deleteExtraFiles && entryPreview.toDelete.length > 0 ? 'true' : undefined}
                              disabled={!canApply}
                              onClick={() => void applyRestore(entry, canApply)}
                            >
                              {applying ? '正在恢复…' : '确认恢复'}
                            </button>
                          </div>
                        </div>
                      </div>
                    </div>
                  ) : null}

                  {receiptHere ? (
                    <div className="tt-detail">
                      <div className="tt-receipt" role="status">
                        <p className="tt-receipt-head">
                          <Check size={12} strokeWidth={1.75} aria-hidden />
                          已恢复到 r{receiptHere.targetRevision}
                        </p>
                        <p className="tt-receipt-summary">
                          覆盖 {receiptHere.receipt.restoredFiles.length} · 补回{' '}
                          {receiptHere.receipt.createdFiles.length} · 删除 {receiptHere.receipt.deletedFiles.length}
                        </p>
                        <p className="tt-receipt-backup">
                          新版本 r{receiptHere.receipt.newRevision} · 恢复前备份{' '}
                          <code className="tt-receipt-id">{receiptHere.receipt.backupSnapshotId}</code>
                        </p>
                      </div>
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ol>
        </div>
      )}

      <footer className="tt-foot">自动快照保留最近 40 份；快照不含 .env、密钥文件、.git 和 node_modules。</footer>
    </section>
  );
}

export default TimeTravelPanel;
