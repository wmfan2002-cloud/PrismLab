import { memo, useMemo } from 'react';
import { ChevronRight, EyeOff, FileDiff } from 'lucide-react';
import { ApiError } from '../../api';
import { ErrorDetail } from '../../ui';
import type { TurnItem } from '../feed/feedStore';
import type { ActivitySummary, FileChangeKind } from '../feed/types';
import { useDisclosure, useLazy, useTranscript } from './context';
import { changeLabel, kindOf } from './presentation';
import DiffView from './activity/DiffView';
import { useDiffNoteChannel } from './activity/DiffNoteContext';

type AggregatedFile = {
  key: string;
  path: string | null;
  hidden: boolean;
  change: FileChangeKind;
  additions: number | null;
  deletions: number | null;
  /** Some edits of this path reported additions and others did not, so the sum is partial. */
  additionsIncomplete: boolean;
  /** Some edits of this path reported deletions and others did not, so the sum is partial. */
  deletionsIncomplete: boolean;
  /** `file_change` entries for this path; the inline diff can only show the latest one. */
  editCount: number;
  activity: ActivitySummary;
  detailId: string | null;
};

const PARTIAL_TITLE = '只合计已报告的行数';
const DEFAULT_VISIBLE_FILES = 3;

function hasPartialCounts(file: AggregatedFile): boolean {
  return (
    (file.additions !== null && file.additionsIncomplete) ||
    (file.deletions !== null && file.deletionsIncomplete)
  );
}

function splitPath(rawPath: string): { name: string; dir: string } {
  const normalized = rawPath.replace(/\\/g, '/');
  const slash = normalized.lastIndexOf('/');
  if (slash < 0) return { name: normalized, dir: '' };
  return { name: normalized.slice(slash + 1), dir: normalized.slice(0, slash) };
}

function collectTurnFiles(items: readonly TurnItem[]): AggregatedFile[] {
  const byPath = new Map<string, AggregatedFile>();
  const hiddenEntries: AggregatedFile[] = [];

  for (const item of items) {
    if (item.kind !== 'activity' || kindOf(item.activity) !== 'file_change') continue;
    const activity = item.activity;
    activity.files.forEach((file, index) => {
      if (!file.path) {
        hiddenEntries.push({
          key: `hidden:${activity.id}:${index}`,
          path: null,
          hidden: file.hidden,
          change: file.change,
          additions: file.additions,
          deletions: file.deletions,
          additionsIncomplete: file.additions === null,
          deletionsIncomplete: file.deletions === null,
          editCount: 1,
          activity,
          detailId: !file.hidden ? file.detail_id : null,
        });
        return;
      }
      const existing = byPath.get(file.path);
      if (!existing) {
        byPath.set(file.path, {
          key: `path:${file.path}`,
          path: file.path,
          hidden: file.hidden,
          change: file.change,
          additions: file.additions,
          deletions: file.deletions,
          additionsIncomplete: file.additions === null,
          deletionsIncomplete: file.deletions === null,
          editCount: 1,
          activity,
          detailId: !file.hidden ? file.detail_id : null,
        });
      } else {
        existing.change = file.change;
        existing.hidden = existing.hidden && file.hidden;
        existing.editCount += 1;
        if (file.additions === null) existing.additionsIncomplete = true;
        else existing.additions = (existing.additions ?? 0) + file.additions;
        if (file.deletions === null) existing.deletionsIncomplete = true;
        else existing.deletions = (existing.deletions ?? 0) + file.deletions;
        if (!file.hidden && file.detail_id) {
          existing.activity = activity;
          existing.detailId = file.detail_id;
        }
      }
    });
  }

  return [...byPath.values(), ...hiddenEntries];
}

function TurnChangedFilesCard({ turnId, items }: { turnId: string; items: readonly TurnItem[] }) {
  const files = useMemo(() => collectTurnFiles(items), [items]);
  const [open, toggle] = useDisclosure(`turn-changed-files:${turnId}`, false);
  const [showAllFiles, toggleShowAllFiles] = useDisclosure(`turn-changed-files-all:${turnId}`, false);

  const totals = useMemo(() => {
    let additions: number | null = null;
    let deletions: number | null = null;
    let additionsIncomplete = false;
    let deletionsIncomplete = false;
    for (const file of files) {
      if (file.additions === null) additionsIncomplete = true;
      else additions = (additions ?? 0) + file.additions;
      if (file.deletions === null) deletionsIncomplete = true;
      else deletions = (deletions ?? 0) + file.deletions;
      if (file.additionsIncomplete) additionsIncomplete = true;
      if (file.deletionsIncomplete) deletionsIncomplete = true;
    }
    const partial =
      (additions !== null && additionsIncomplete) || (deletions !== null && deletionsIncomplete);
    return { additions, deletions, partial };
  }, [files]);

  if (files.length === 0) return null;

  if (files.length === 1) {
    return (
      <section className="turn-changed-files is-single" aria-label="本轮修改的文件">
        <ChangedFileRow turnId={turnId} file={files[0]} single/>
      </section>
    );
  }

  const hasOverflow = files.length > DEFAULT_VISIBLE_FILES;
  const visibleFiles = hasOverflow && !showAllFiles ? files.slice(0, DEFAULT_VISIBLE_FILES) : files;

  return (
    <section className="turn-changed-files" data-open={open ? 'true' : 'false'} aria-label={`本轮已修改 ${files.length} 个文件`}>
      <button
        type="button"
        className="turn-changed-files-header"
        aria-expanded={open}
        onClick={toggle}
      >
        <span className="turn-changed-files-badge" aria-hidden="true">
          <FileDiff className="turn-changed-files-icon" size={15} strokeWidth={1.75}/>
        </span>
        <span className="turn-changed-files-heading">
          <span className="turn-changed-files-title">已修改 {files.length} 个文件</span>
          {(totals.additions !== null || totals.deletions !== null || totals.partial) && (
            <span className="turn-changed-files-sub">
              {(totals.additions !== null || totals.deletions !== null) && (
                <span className="turn-changed-files-stats">
                  {totals.additions !== null && <span className="diff-stat-add">+{totals.additions}</span>}
                  {totals.deletions !== null && <span className="diff-stat-del">−{totals.deletions}</span>}
                </span>
              )}
              {totals.partial && (
                <span className="activity-note turn-changed-file-partial" title={PARTIAL_TITLE}>
                  部分已报告
                </span>
              )}
            </span>
          )}
        </span>
        <span className="turn-changed-files-cue">
          <span>{open ? '收起' : '审查'}</span>
          <ChevronRight className="turn-changed-files-chevron" size={12} strokeWidth={1.75} aria-hidden/>
        </span>
      </button>
      <div className="transcript-accordion" data-open={open ? 'true' : 'false'}>
        <div className="transcript-accordion-inner">
          {open && (
            <>
              <ul className="turn-changed-files-list">
                {visibleFiles.map(file => (
                  <li key={file.key}>
                    <ChangedFileRow turnId={turnId} file={file}/>
                  </li>
                ))}
              </ul>
              {hasOverflow && (
                <button
                  type="button"
                  className="turn-changed-files-more"
                  aria-expanded={showAllFiles}
                  onClick={toggleShowAllFiles}
                >
                  {showAllFiles ? '收起文件列表' : `展开其余 ${files.length - DEFAULT_VISIBLE_FILES} 个文件`}
                </button>
              )}
            </>
          )}
        </div>
      </div>
    </section>
  );
}

function ChangedFileRow({ turnId, file, single = false }: { turnId: string; file: AggregatedFile; single?: boolean }) {
  const { loaders, onOpenFile, fileActionsDisabled } = useTranscript();
  const [diffOpen, toggleDiff] = useDisclosure(`turn-changed-diff:${turnId}:${file.key}`, false);
  const readable = !file.hidden && !!file.detailId && !!loaders.detail;
  const openable = !!onOpenFile && !fileActionsDisabled && !!file.path && !file.hidden;
  const label = file.path ?? '路径已隐藏';
  const { name, dir } = file.path ? splitPath(file.path) : { name: '路径已隐藏', dir: '' };
  const partial = hasPartialCounts(file);
  const statsTitle = [
    partial ? PARTIAL_TITLE : null,
    file.editCount > 1 ? `共 ${file.editCount} 次编辑` : null,
  ].filter((part): part is string => !!part).join('；');

  return (
    <div className="turn-changed-file-item" data-change={file.change} data-diff-open={diffOpen && readable ? 'true' : undefined}>
      <div className="turn-changed-file-row">
        {single && (
          <span className="turn-changed-files-badge" aria-hidden="true">
            <FileDiff className="turn-changed-files-icon" size={14} strokeWidth={1.75}/>
          </span>
        )}
        <span className={`file-change-kind ${file.change}`}>{changeLabel(file.change)}</span>
        {openable ? (
          <button
            type="button"
            className="turn-changed-file-link"
            title={file.path ?? undefined}
            onClick={() => onOpenFile!({ path: file.path! })}
          >
            <span className="turn-changed-file-name">{name}</span>
            {dir && <span className="turn-changed-file-dir">{dir}</span>}
          </button>
        ) : (
          <span className="turn-changed-file-link" title={label}>
            <span className="turn-changed-file-name">{name}</span>
            {dir && <span className="turn-changed-file-dir">{dir}</span>}
          </span>
        )}
        <span className="turn-changed-file-meta">
          {(file.additions !== null || file.deletions !== null) && (
            <span className="turn-changed-files-stats" title={statsTitle || undefined}>
              {file.additions !== null && <span className="diff-stat-add">+{file.additions}</span>}
              {file.deletions !== null && <span className="diff-stat-del">−{file.deletions}</span>}
            </span>
          )}
          {partial && (
            <span className="activity-note turn-changed-file-partial" title={PARTIAL_TITLE}>
              部分已报告
            </span>
          )}
          {file.hidden ? (
            <span className="file-hidden"><EyeOff size={12} aria-hidden/>已隐藏</span>
          ) : readable ? (
            <button
              type="button"
              className={single ? 'turn-changed-files-cue turn-changed-diff-toggle is-cue' : 'turn-changed-diff-toggle'}
              aria-expanded={diffOpen}
              onClick={toggleDiff}
            >
              <span>{single ? (diffOpen ? '收起' : '审查') : (diffOpen ? '收起差异' : '差异')}</span>
              {single && <ChevronRight className="turn-changed-files-chevron" size={12} aria-hidden/>}
            </button>
          ) : single && openable ? (
            <button
              type="button"
              className="turn-changed-files-cue turn-changed-diff-toggle is-cue"
              onClick={() => onOpenFile!({ path: file.path! })}
            >
              <span>查看</span>
              <ChevronRight className="turn-changed-files-chevron" size={12} aria-hidden/>
            </button>
          ) : null}
        </span>
      </div>
      {diffOpen && readable && (
        <div className="turn-changed-file-diff">
          {file.editCount > 1 && (
            <p className="activity-note">
              共 {file.editCount} 次编辑，这里显示最近一次差异。
            </p>
          )}
          <InlineFileDiff activity={file.activity} detailId={file.detailId!} label={label} notePath={file.path}/>
        </div>
      )}
    </div>
  );
}

function InlineFileDiff({ activity, detailId, label, notePath }: { activity: ActivitySummary; detailId: string; label: string; notePath: string | null }) {
  const { loaders } = useTranscript();
  const load = loaders.detail!;
  const channel = useDiffNoteChannel(activity);
  const notes = channel && notePath ? { channel, activityId: activity.id, path: notePath } : undefined;
  const diff = useLazy(async () => {
    const value = await load(activity.id, detailId);
    if (value.id !== detailId || value.kind !== 'diff' || value.file_path !== label) {
      throw new ApiError('diff_scope_mismatch', '返回的差异不属于所选文件，请重新读取。', 409);
    }
    return value;
  }, `${activity.id}:${detailId}:${activity.rev}`, true);
  const saved = diff.value?.id === detailId && diff.value.file_path === label ? diff.value : undefined;
  return <>
    {diff.status === 'error' && <div className="activity-error" role="alert"><span>差异没有载入，请重试。</span><button type="button" className="text-button" onClick={diff.start}>重试</button><ErrorDetail text={diff.error}/></div>}
    {saved ? <DiffView text={saved.text} truncated={saved.truncated} label={label} notes={notes}/> : diff.status !== 'error' && <p className="activity-note">正在读取差异…</p>}
  </>;
}

export default memo(TurnChangedFilesCard);
