import { useEffect, useState } from 'react';
import { ChevronDown, CloudOff, Info, RefreshCw } from 'lucide-react';
import { Button, IconButton } from '../ui';
import { useDraftScope, retryDrafts, resolveDraft, draftHasContent, record, sameDraftValue } from './store';
import type { DraftKind } from './types';

const LABEL: Record<DraftKind, string> = { composer: '主对话文字', references: '资料与资源引用', questions: '问题答复', queue: '待发送队列', run: '运行消息与行意见', approvals: '拒绝理由', material_comments: '材料片段评论' };
function readable(value: unknown): string {
  if (typeof value === 'string') return value;
  if (value === null) return '空草稿';
  if (Array.isArray(value)) return value.map(readable).filter(Boolean).join('\n\n');
  if (typeof value !== 'object') return '';
  const valueRecord = value as Record<string, unknown>;
  const own = ['text', 'message', 'answer', 'reason', 'name', 'title', 'preview', 'path', 'quote'].filter(key => typeof valueRecord[key] === 'string').map(key => valueRecord[key] as string).filter(Boolean);
  const nested = Object.entries(valueRecord).filter(([key, item]) => key !== 'source' && key !== 'reference' && item && typeof item === 'object').map(([, item]) => readable(item)).filter(Boolean);
  return [...own, ...nested].join('\n\n');
}
function pendingChoices(local: unknown, remote: unknown) {
  const own = record(local) && record(local.pending) ? local.pending : null;
  const saved = record(remote) && record(remote.pending) ? remote.pending : null;
  const unknown = [own, saved].filter(item => item?.stage === 'unconfirmed');
  if (!unknown.length) return { local: true, saved: true, protected: false };
  const same = unknown.every(item => item?.operation === unknown[0]?.operation && sameDraftValue(item?.body, unknown[0]?.body));
  const matches = (item: typeof own) => same && item?.stage === 'unconfirmed' && item.operation === unknown[0]?.operation && sameDraftValue(item.body, unknown[0]?.body);
  return { local: matches(own), saved: matches(saved), protected: true };
}
export default function DraftSyncNotice({ scope: id, kinds, draftKey, draftKeyPrefix }: { scope: string; kinds?: readonly DraftKind[]; draftKey?: string; draftKeyPrefix?: string }) {
  const scope = useDraftScope(id);
  const [retrying, setRetrying] = useState(false);
  const [detailOpen, setDetailOpen] = useState(false);
  const [openConflictKey, setOpenConflictKey] = useState<string | null>(null);

  const entries = scope.api
    ? [...scope.entries.values()].filter(entry => (!kinds || kinds.includes(entry.kind)) && (draftKey === undefined || entry.key === draftKey) && (draftKeyPrefix === undefined || entry.key.startsWith(draftKeyPrefix)))
    : [];
  const conflicts = entries.filter(entry => entry.conflict);
  const saveFailures = entries.filter(entry => Boolean(entry.error) && draftHasContent(entry));

  useEffect(() => {
    if (saveFailures.length === 0) setDetailOpen(false);
  }, [saveFailures.length]);

  // Never surface transient/initial load failures or empty drafts: local typing stays safely in memory.
  if (!scope.api || (saveFailures.length === 0 && conflicts.length === 0)) return null;

  const isRetrying = retrying || saveFailures.some(entry => Boolean(entry.writing));
  const detailMessage = saveFailures[0]?.error?.message?.trim() ?? '';

  function handleRetrySave() {
    if (!scope.enabled || isRetrying) return;
    setRetrying(true);
    void retryDrafts(id).finally(() => setRetrying(false));
  }

  return (
    <section className="draft-sync-issues" aria-label="草稿保存状态">
      {saveFailures.length > 0 && (
        <div className="draft-sync-strip" role="status">
          <div className="draft-sync-strip-main">
            <CloudOff size={13} strokeWidth={1.75} aria-hidden="true"/>
            <span className="draft-sync-strip-text">草稿暂未同步，内容保留在当前窗口</span>
            <span className="draft-sync-strip-actions">
              {detailMessage && (
                <IconButton
                  size="xs"
                  label={detailOpen ? '收起草稿同步详情' : '查看草稿同步详情'}
                  title={detailOpen ? '收起同步详情' : '查看同步详情'}
                  aria-expanded={detailOpen}
                  icon={<Info size={13} strokeWidth={1.75} aria-hidden="true"/>}
                  onClick={() => setDetailOpen(open => !open)}
                />
              )}
              <IconButton
                size="xs"
                label="重试同步草稿"
                title="重试同步草稿"
                aria-busy={isRetrying || undefined}
                disabled={!scope.enabled || isRetrying}
                icon={<RefreshCw size={13} strokeWidth={1.75} className={isRetrying ? 'spin' : undefined} aria-hidden="true"/>}
                onClick={handleRetrySave}
              />
            </span>
          </div>
          {detailOpen && detailMessage && (
            <p className="draft-sync-strip-detail">{detailMessage}</p>
          )}
        </div>
      )}
      {conflicts.map(entry => {
        const conflictKey = `${entry.kind}:${entry.key}`;
        const expanded = openConflictKey === conflictKey;
        const choices = entry.kind === 'material_comments' ? pendingChoices(entry.value, entry.conflict!.value) : { local: true, saved: true, protected: false };
        return (
          <div className="draft-sync-conflict" key={conflictKey}>
            <div className="draft-sync-conflict-head">
              <strong>{LABEL[entry.kind]}与已保存内容不同</strong>
              <button
                type="button"
                className="draft-sync-toggle"
                aria-expanded={expanded}
                onClick={() => setOpenConflictKey(current => current === conflictKey ? null : conflictKey)}
              >
                <span>{expanded ? '收起对比' : '查看两份内容'}</span>
                <ChevronDown size={13} strokeWidth={1.75} className={expanded ? 'is-rotated' : undefined} aria-hidden="true"/>
              </button>
            </div>
            {expanded && (
              <div className="draft-sync-comparison">
                <section><h4>本窗口</h4><pre>{readable(entry.value) || '空草稿'}</pre></section>
                <section><h4>已保存</h4><pre>{readable(entry.conflict!.value) || '空草稿'}</pre></section>
              </div>
            )}
            {choices.protected && <p className="draft-sync-strip-detail">原评论请求尚待确认，选择保留原请求的草稿，再回材料评论核对同一命令。</p>}
            <div className="draft-sync-conflict-actions">
              <Button size="sm" variant="quiet" disabled={!!entry.writing || !choices.saved} onClick={() => resolveDraft(id, entry, 'saved')}>使用已保存草稿</Button>
              <Button size="sm" variant="secondary" disabled={!!entry.writing || !choices.local} onClick={() => resolveDraft(id, entry, 'local')}>保存本窗口草稿</Button>
            </div>
          </div>
        );
      })}
    </section>
  );
}
