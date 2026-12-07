import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Archive,
  ArchiveRestore,
  BookOpenCheck,
  FileCode2,
  FolderGit2,
  RefreshCw,
  Search,
  ShieldAlert,
  ShieldCheck,
  X,
} from 'lucide-react';
import {
  asApiError,
  type ApiClient,
  type CuratedSkillRecord,
  type CuratedSkillRevisionContent,
  type ResearchCuratedSkillItem,
  type ResearchSkillCategory,
} from '../api';
import { Button, IconButton, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';

const ARCHIVE_REASON_REQUIRED = '请填写归档理由（归档将保留全部历史修订）。';

export interface CuratedResearchCatalogProps {
  api: ApiClient;
  projectId?: string;
  connected: boolean;
  query?: string;
  onQueryChange?: (query: string) => void;
}

const RESEARCH_CATEGORIES: readonly { id: '' | ResearchSkillCategory; label: string }[] = [
  { id: '', label: '全部' },
  { id: 'literature', label: '文献' },
  { id: 'experiment_design', label: '实验设计' },
  { id: 'data_and_figures', label: '数据与图表' },
  { id: 'paper_writing', label: '论文写作' },
  { id: 'peer_review', label: '同行评审' },
  { id: 'reproducibility', label: '可复现性' },
];

const CATEGORY_LABELS: Record<ResearchSkillCategory, string> = {
  literature: '文献',
  experiment_design: '实验设计',
  data_and_figures: '数据与图表',
  paper_writing: '论文写作',
  peer_review: '同行评审',
  reproducibility: '可复现性',
};

function formatRevisionTime(ms: number): string {
  if (!Number.isFinite(ms)) return '—';
  return new Date(ms).toLocaleDateString('zh-CN', { year: 'numeric', month: '2-digit', day: '2-digit' });
}

function shortHash(sha256: string): string {
  return sha256.length > 12 ? `${sha256.slice(0, 12)}…` : sha256;
}

export default function CuratedResearchCatalog({
  api,
  projectId,
  connected,
  query,
  onQueryChange,
}: CuratedResearchCatalogProps) {
  const [selectedCategory, setSelectedCategory] = useState<'' | ResearchSkillCategory>('');
  const [localQuery, setLocalQuery] = useState(query ?? '');
  const controlledSearch = query !== undefined && onQueryChange !== undefined;
  const searchQuery = controlledSearch ? query : localQuery;

  const [catalogItems, setCatalogItems] = useState<ResearchCuratedSkillItem[] | null>(null);
  const [catalogCount, setCatalogCount] = useState(0);
  const [auditPolicy, setAuditPolicy] = useState<string>('');
  const [catalogLoading, setCatalogLoading] = useState(false);
  const [catalogError, setCatalogError] = useState('');
  const [catalogReload, setCatalogReload] = useState(0);

  const [includeArchived, setIncludeArchived] = useState(false);
  const [curatedSkills, setCuratedSkills] = useState<CuratedSkillRecord[] | null>(null);
  const [curatedLoading, setCuratedLoading] = useState(false);
  const [curatedError, setCuratedError] = useState('');
  const [curatorNotice, setCuratorNotice] = useState<string | null>(null);
  const [curatorReload, setCuratorReload] = useState(0);

  const [archivingSkill, setArchivingSkill] = useState<CuratedSkillRecord | null>(null);
  const [archiveActor, setArchiveActor] = useState('researcher');
  const [archiveReason, setArchiveReason] = useState('');
  const [archiveBusy, setArchiveBusy] = useState(false);
  const [archiveError, setArchiveError] = useState('');
  const [restoringSkillId, setRestoringSkillId] = useState<string | null>(null);

  const [revisionPreview, setRevisionPreview] = useState<{
    skill: CuratedSkillRecord;
    content: CuratedSkillRevisionContent | null;
    expectedSha256: string | null;
    loading: boolean;
    error: string;
  } | null>(null);

  const mountedRef = useRef(true);
  const activeProjectIdRef = useRef(projectId);
  activeProjectIdRef.current = projectId;
  const curatorScopeEpochRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      curatorScopeEpochRef.current += 1;
    };
  }, []);

  useEffect(() => {
    curatorScopeEpochRef.current += 1;
    setArchivingSkill(null);
    setArchiveActor('researcher');
    setArchiveReason('');
    setArchiveBusy(false);
    setArchiveError('');
    setCuratorNotice(null);
    setRestoringSkillId(null);
    setRevisionPreview(null);
    setCuratedSkills(null);
    setCuratedError('');
  }, [projectId]);

  useEffect(() => {
    if (!controlledSearch && query !== undefined) {
      setLocalQuery(query);
    }
  }, [controlledSearch, query]);

  const hasResearchCatalogApi = typeof (api as Partial<ApiClient>).researchCuratedSkills === 'function';
  const hasCuratorListApi = typeof (api as Partial<ApiClient>).listCuratedSkills === 'function';
  const hasCuratorArchiveApi = typeof (api as Partial<ApiClient>).archiveCuratedSkill === 'function';
  const hasCuratorRestoreApi = typeof (api as Partial<ApiClient>).restoreCuratedSkill === 'function';
  const hasRevisionReadApi = typeof (api as Partial<ApiClient>).readCuratedSkillRevision === 'function';
  const showCurator = Boolean(projectId) && hasCuratorListApi;

  const trimmedQuery = searchQuery.trim();

  useEffect(() => {
    if (!hasResearchCatalogApi) {
      setCatalogItems(null);
      setCatalogError('');
      setCatalogLoading(false);
      return;
    }
    if (!connected) return;

    const controller = new AbortController();
    let active = true;
    setCatalogLoading(true);
    setCatalogError('');

    void api
      .researchCuratedSkills({
        category: selectedCategory || undefined,
        q: trimmedQuery || undefined,
        signal: controller.signal,
      })
      .then(response => {
        if (!active) return;
        setCatalogItems(response.items);
        setCatalogCount(response.count);
        setAuditPolicy(response.audit_policy);
      })
      .catch(cause => {
        if (!active || controller.signal.aborted) return;
        setCatalogError(asApiError(cause).message);
      })
      .finally(() => {
        if (active) setCatalogLoading(false);
      });

    return () => {
      active = false;
      controller.abort();
    };
  }, [api, connected, hasResearchCatalogApi, selectedCategory, trimmedQuery, catalogReload]);

  useEffect(() => {
    if (!showCurator || !projectId) {
      setCuratedSkills(null);
      setCuratedError('');
      setCuratedLoading(false);
      return;
    }
    if (!connected) return;

    const controller = new AbortController();
    let active = true;
    setCuratedLoading(true);
    setCuratedError('');

    void api
      .listCuratedSkills(projectId, {
        includeArchived,
        signal: controller.signal,
      })
      .then(items => {
        if (!active) return;
        setCuratedSkills(items);
      })
      .catch(cause => {
        if (!active || controller.signal.aborted) return;
        setCuratedError(asApiError(cause).message);
      })
      .finally(() => {
        if (active) setCuratedLoading(false);
      });

    return () => {
      active = false;
      controller.abort();
    };
  }, [api, connected, showCurator, projectId, includeArchived, curatorReload]);

  const updateSearch = useCallback(
    (next: string) => {
      if (controlledSearch) onQueryChange?.(next);
      else setLocalQuery(next);
    },
    [controlledSearch, onQueryChange],
  );

  function openArchiveDialog(skill: CuratedSkillRecord) {
    setArchivingSkill(skill);
    setArchiveActor('researcher');
    setArchiveReason('');
    setArchiveError('');
    setCuratorNotice(null);
  }

  async function submitArchive() {
    const targetProjectId = projectId;
    const targetSkill = archivingSkill;
    if (!targetProjectId || !targetSkill || !hasCuratorArchiveApi) return;
    const reason = archiveReason.trim();
    const actor = archiveActor.trim() || 'researcher';
    if (!reason) {
      setArchiveError(ARCHIVE_REASON_REQUIRED);
      return;
    }

    const scopeEpoch = curatorScopeEpochRef.current;
    const isStale = () =>
      !mountedRef.current
      || activeProjectIdRef.current !== targetProjectId
      || curatorScopeEpochRef.current !== scopeEpoch;

    setArchiveBusy(true);
    setArchiveError('');
    try {
      const updated = await api.archiveCuratedSkill(targetProjectId, targetSkill.skill_id, {
        actor,
        reason,
      });
      if (isStale()) return;
      setArchivingSkill(null);
      setCuratorNotice(`已归档「${updated.skill_id}」（保留全部 ${updated.revisions.length} 个历史修订）。`);
      setCuratedSkills(prev => {
        if (!prev) return null;
        if (!includeArchived) return prev.filter(item => item.skill_id !== updated.skill_id);
        return prev.map(item => (item.skill_id === updated.skill_id ? updated : item));
      });
      setCuratorReload(v => v + 1);
    } catch (cause) {
      if (isStale()) return;
      setArchiveError(asApiError(cause).message);
    } finally {
      if (!isStale()) {
        setArchiveBusy(false);
      }
    }
  }

  async function handleRestore(skill: CuratedSkillRecord) {
    const targetProjectId = projectId;
    if (!targetProjectId || !hasCuratorRestoreApi) return;
    const scopeEpoch = curatorScopeEpochRef.current;
    const isStale = () =>
      !mountedRef.current
      || activeProjectIdRef.current !== targetProjectId
      || curatorScopeEpochRef.current !== scopeEpoch;

    setRestoringSkillId(skill.skill_id);
    setCuratedError('');
    setCuratorNotice(null);
    try {
      const restored = await api.restoreCuratedSkill(targetProjectId, skill.skill_id, {
        actor: 'researcher',
      });
      if (isStale()) return;
      setCuratedSkills(prev => (prev ? prev.map(item => (item.skill_id === restored.skill_id ? restored : item)) : [restored]));
      setCuratorNotice(`已从归档恢复「${restored.skill_id}」。`);
      setCuratorReload(v => v + 1);
    } catch (cause) {
      if (isStale()) return;
      setCuratedError(asApiError(cause).message);
    } finally {
      if (!isStale()) {
        setRestoringSkillId(null);
      }
    }
  }

  async function openRevisionContent(skill: CuratedSkillRecord) {
    const targetProjectId = projectId;
    if (!targetProjectId || !hasRevisionReadApi) return;
    const scopeEpoch = curatorScopeEpochRef.current;
    const isStale = () =>
      !mountedRef.current
      || activeProjectIdRef.current !== targetProjectId
      || curatorScopeEpochRef.current !== scopeEpoch;

    const meta = skill.revisions.find(item => item.revision === skill.current_revision) ?? skill.revisions.at(-1);
    setRevisionPreview({
      skill,
      content: null,
      expectedSha256: meta?.sha256 ?? null,
      loading: true,
      error: '',
    });
    try {
      const content = await api.readCuratedSkillRevision(targetProjectId, skill.skill_id, skill.current_revision);
      if (isStale()) return;
      setRevisionPreview(current => (
        current && current.skill.skill_id === skill.skill_id
          ? { ...current, content, loading: false }
          : current
      ));
    } catch (cause) {
      if (isStale()) return;
      const message = asApiError(cause).message;
      setRevisionPreview(current => (
        current && current.skill.skill_id === skill.skill_id
          ? { ...current, error: message, loading: false }
          : current
      ));
    }
  }

  return (
    <div className="resource-pane curated-research-workspace" aria-label="SPDX 科研精选与 Skill Curator 工作区">
      <section className="curated-section" aria-label="SPDX 科研技能精选目录">
        <header className="curated-section-header">
          <div className="curated-heading-group">
            <h2>
              <BookOpenCheck size={16} aria-hidden="true" />
              <span>SPDX 科研技能精选目录</span>
            </h2>
            <p className="curated-subtitle">仅收录已通过 SPDX 宽松许可审计的科研技能包。</p>
          </div>
          <div className="curated-header-meta">
            {auditPolicy && (
              <span className="curated-policy-pill">
                <ShieldCheck size={12} aria-hidden="true" />
                <span>{auditPolicy === 'spdx_permissive_only' ? 'SPDX 宽松许可审计' : auditPolicy}</span>
              </span>
            )}
            <span className="curated-count-pill">{catalogCount} 项</span>
            {hasResearchCatalogApi && (
              <IconButton
                size="sm"
                label="刷新目录"
                icon={<RefreshCw size={16} />}
                busy={catalogLoading}
                disabled={!connected || catalogLoading}
                onClick={() => setCatalogReload(v => v + 1)}
              />
            )}
          </div>
        </header>

        <div className="curated-filter-bar">
          <div className="resource-builtin-categories curated-category-pills" role="group" aria-label="科研技能分类筛选">
            {RESEARCH_CATEGORIES.map(category => (
              <button
                key={category.id || 'all'}
                type="button"
                aria-pressed={selectedCategory === category.id}
                onClick={() => setSelectedCategory(category.id)}
              >
                {category.label}
              </button>
            ))}
          </div>

          {!controlledSearch && (
            <div className="resource-search curated-search-input">
              <Search size={16} aria-hidden="true" />
              <input
                type="search"
                aria-label="搜索科研精选技能"
                value={searchQuery}
                onChange={event => updateSearch(event.target.value)}
                placeholder="名称、标签或用途"
              />
              {searchQuery && (
                <IconButton
                  size="sm"
                  label="清空科研精选搜索"
                  icon={<X size={16} />}
                  onClick={() => updateSearch('')}
                />
              )}
            </div>
          )}
        </div>

        {!hasResearchCatalogApi && (
          <Notice tone="info" compact role="status">
            当前服务尚未提供科研精选目录接口。
          </Notice>
        )}

        {hasResearchCatalogApi && !connected && (
          <Notice tone="warning" compact role="status">
            本地服务未连接，目录可能不是最新。
          </Notice>
        )}

        {hasResearchCatalogApi && catalogError && (
          <ErrorNotice
            tone="error"
            compact
            role="alert"
            summary="科研精选目录没有载入，请重试。"
            detail={catalogError}
            action={<Button size="sm" onClick={() => setCatalogReload(v => v + 1)} disabled={!connected}>重新读取</Button>}
          />
        )}

        {hasResearchCatalogApi && !catalogError && catalogLoading && catalogItems === null && (
          <div className="curated-empty" role="status">
            正在读取…
          </div>
        )}

        {hasResearchCatalogApi && !catalogError && catalogItems !== null && catalogItems.length === 0 && (
          <div className="curated-empty">
            <h3>没有匹配的科研精选技能</h3>
            {(selectedCategory !== '' || trimmedQuery !== '') && (
              <Button
                size="sm"
                onClick={() => {
                  setSelectedCategory('');
                  updateSearch('');
                }}
              >
                清空筛选
              </Button>
            )}
          </div>
        )}

        {hasResearchCatalogApi && catalogItems && catalogItems.length > 0 && (
          <ul className="curated-catalog-grid" aria-label="精选科研技能列表">
            {catalogItems.map(item => {
              const isDualReviewPack = item.id === 'prismlab-dual-review-pack';
              return (
                <li key={item.id} className="curated-catalog-card" data-category={item.category}>
                  <div className="curated-card-top">
                    <div className="curated-card-title-row">
                      <h3>{item.name}</h3>
                      {isDualReviewPack && <span className="curated-pack-badge">自建双审包</span>}
                    </div>
                    <div className="curated-card-badges">
                      <span className="curated-category-badge">{CATEGORY_LABELS[item.category] ?? item.category}</span>
                      <span className="curated-spdx-badge" data-license={item.spdx_license}>
                        <ShieldCheck size={11} aria-hidden="true" />
                        <span>SPDX: {item.spdx_license}</span>
                      </span>
                    </div>
                  </div>

                  <p className="curated-card-summary">{item.summary}</p>

                  {item.tags.length > 0 && (
                    <div className="curated-tag-list" aria-label="技能标签">
                      {item.tags.map(tag => (
                        <span key={tag} className="curated-tag-chip">
                          {tag}
                        </span>
                      ))}
                    </div>
                  )}

                  {item.excluded_subpaths.length > 0 && (
                    <div className="curated-excluded-note" role="note" aria-label="已排除的非兼容子路径">
                      <ShieldAlert size={13} aria-hidden="true" />
                      <div>
                        <strong>已排除不兼容子路径：</strong>
                        <span>{item.excluded_subpaths.join('、')}</span>
                      </div>
                    </div>
                  )}

                  <dl className="curated-source-facts">
                    <div>
                      <dt>来源仓库</dt>
                      <dd className="curated-mono" title={item.source_repo}>
                        <FolderGit2 size={12} aria-hidden="true" />
                        <span>{item.source_repo}</span>
                      </dd>
                    </div>
                    <div>
                      <dt>技能路径</dt>
                      <dd className="curated-mono" title={item.source_path}>
                        <code>{item.source_path}</code>
                      </dd>
                    </div>
                    <div>
                      <dt>审计日期</dt>
                      <dd className="curated-mono">{item.verified_audit_date}</dd>
                    </div>
                  </dl>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      {showCurator && (
        <section className="curated-section curated-curator-section" aria-label="项目级 Skill Curator">
          <header className="curated-section-header">
            <div className="curated-heading-group">
              <h2>
                <Archive size={16} aria-hidden="true" />
                <span>项目级 Skill Curator</span>
              </h2>
            </div>
            <div className="curated-header-meta">
              <label className="curated-archive-toggle">
                <input
                  type="checkbox"
                  checked={includeArchived}
                  onChange={event => {
                    setIncludeArchived(event.target.checked);
                    setCuratorNotice(null);
                  }}
                />
                <span>显示已归档</span>
              </label>
              <IconButton
                size="sm"
                label="刷新托管技能"
                icon={<RefreshCw size={16} />}
                busy={curatedLoading}
                disabled={!connected || curatedLoading}
                onClick={() => setCuratorReload(v => v + 1)}
              />
            </div>
          </header>

          {curatorNotice && (
            <Notice tone="info" compact role="status">
              {curatorNotice}
            </Notice>
          )}

          {curatedError && (
            <ErrorNotice
              tone="error"
              compact
              role="alert"
              summary="未能完成技能托管操作，请重试。"
              detail={curatedError}
              action={<Button size="sm" onClick={() => setCuratorReload(v => v + 1)} disabled={!connected}>重新读取</Button>}
            />
          )}

          {curatedLoading && curatedSkills === null && (
            <div className="curated-empty" role="status">
              正在读取…
            </div>
          )}

          {!curatedLoading && curatedSkills !== null && curatedSkills.length === 0 && (
            <div className="curated-empty">
              <h3>{includeArchived ? '当前项目还没有托管的 Skill' : '当前项目没有活跃的托管 Skill'}</h3>
            </div>
          )}

          {curatedSkills && curatedSkills.length > 0 && (
            <ul className="curated-curator-list" aria-label="项目托管技能列表">
              {curatedSkills.map(skill => {
                const isArchived = skill.status.status === 'archived';
                const currentRev =
                  skill.revisions.find(rev => rev.revision === skill.current_revision) ?? skill.revisions.at(-1);
                const shaChecksum = currentRev?.sha256 ?? '';
                const hasValidSha = /^[a-f0-9]{64}$/i.test(shaChecksum);

                return (
                  <li
                    key={skill.skill_id}
                    className="curated-curator-item"
                    data-status={skill.status.status}
                  >
                    <div className="curated-curator-main">
                      <div className="curated-curator-title-row">
                        <code className="curated-skill-id">{skill.skill_id}</code>
                        <span
                          className={`curated-status-pill ${isArchived ? 'is-archived' : 'is-active'}`}
                        >
                          {isArchived ? '已归档' : '活跃中'}
                        </span>
                        <span className="curated-rev-pill">
                          v{skill.current_revision} · 共 {skill.revisions.length} 个修订
                        </span>
                        {currentRev?.spdx_license && (
                          <span className="curated-spdx-badge">SPDX: {currentRev.spdx_license}</span>
                        )}
                      </div>

                      {currentRev && (
                        <div className="curated-curator-meta">
                          <span>{currentRev.summary || '（无修订摘要）'}</span>
                          <span aria-hidden="true">·</span>
                          <span>更新人 {currentRev.actor}</span>
                          <span aria-hidden="true">·</span>
                          <span>{formatRevisionTime(currentRev.created_at_ms)}</span>
                        </div>
                      )}

                      <div className="curated-integrity-row">
                        <span
                          className={`curated-sha-pill ${hasValidSha ? 'is-verified' : 'is-unverified'}`}
                          title={shaChecksum ? `SHA-256: ${shaChecksum}` : '未记录 SHA-256'}
                        >
                          <ShieldCheck size={12} aria-hidden="true" />
                          <span>
                            {hasValidSha
                              ? `SHA-256 完整 (${shortHash(shaChecksum)})`
                              : '未取得 SHA-256 摘要'}
                          </span>
                        </span>
                        {currentRev && (
                          <span className="curated-bytes-meta">
                            正文 {currentRev.content_bytes} 字节 · 第 {skill.generation} 代
                          </span>
                        )}
                      </div>

                      {skill.status.status === 'archived' && (
                        <p className="curated-archive-reason" role="note">
                          归档理由：{skill.status.reason}（由 {skill.status.archived_by} 于{' '}
                          {formatRevisionTime(skill.status.archived_at_ms)} 归档 · 保留全部历史修订）
                        </p>
                      )}
                    </div>

                    <div className="curated-curator-actions">
                      {hasRevisionReadApi && (
                        <Button
                          size="sm"
                          variant="quiet"
                          icon={<FileCode2 size={14} />}
                          disabled={!connected}
                          onClick={() => void openRevisionContent(skill)}
                        >
                          查看修订
                        </Button>
                      )}
                      {!isArchived && hasCuratorArchiveApi && (
                        <Button
                          size="sm"
                          variant="secondary"
                          icon={<Archive size={14} />}
                          disabled={!connected || archiveBusy}
                          onClick={() => openArchiveDialog(skill)}
                        >
                          归档
                        </Button>
                      )}
                      {isArchived && hasCuratorRestoreApi && (
                        <Button
                          size="sm"
                          variant="primary"
                          icon={<ArchiveRestore size={14} />}
                          busy={restoringSkillId === skill.skill_id}
                          disabled={!connected || restoringSkillId !== null}
                          onClick={() => void handleRestore(skill)}
                        >
                          从归档恢复
                        </Button>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>
      )}

      {archivingSkill && (
        <Modal
          title={`归档「${archivingSkill.skill_id}」`}
          onClose={() => {
            if (!archiveBusy) setArchivingSkill(null);
          }}
          closeDisabled={archiveBusy}
        >
          <div className="modal-body curated-archive-modal">
            <Notice tone="info" compact role="status">
              归档保留全部历史修订，之后可随时恢复。
            </Notice>
            <label className="curated-field">
              <span>操作者</span>
              <input
                type="text"
                aria-label="归档操作者"
                value={archiveActor}
                onChange={event => setArchiveActor(event.target.value)}
                disabled={archiveBusy}
              />
            </label>
            <label className="curated-field">
              <span>归档理由（必填）</span>
              <textarea
                aria-label="归档理由"
                rows={3}
                value={archiveReason}
                placeholder="说明为什么将此技能归档，例如：当前方法已由新版工作流替代"
                onChange={event => setArchiveReason(event.target.value)}
                disabled={archiveBusy}
              />
            </label>
            {archiveError && (
              <ErrorNotice
                tone="error"
                compact
                role="alert"
                summary={archiveError === ARCHIVE_REASON_REQUIRED ? archiveError : '归档失败，请重试。'}
                detail={archiveError}
              />
            )}
          </div>
          <ModalFooter>
            <Button onClick={() => setArchivingSkill(null)} disabled={archiveBusy}>
              取消
            </Button>
            <Button
              variant="primary"
              busy={archiveBusy}
              disabled={!connected || archiveBusy}
              onClick={() => void submitArchive()}
            >
              确认归档
            </Button>
          </ModalFooter>
        </Modal>
      )}

      {revisionPreview && (
        <Modal
          title={`${revisionPreview.skill.skill_id} · v${revisionPreview.skill.current_revision}`}
          onClose={() => setRevisionPreview(null)}
          wide
        >
          <div className="modal-body curated-revision-modal">
            {revisionPreview.loading && <p role="status">正在读取…</p>}
            {revisionPreview.error && (
              <ErrorNotice
                tone="error"
                compact
                role="alert"
                summary="修订内容没有载入，请关闭后重试。"
                detail={revisionPreview.error}
              />
            )}
            {revisionPreview.content && (
              <>
                <div className="curated-revision-checksum" role="status">
                  <ShieldCheck size={14} aria-hidden="true" />
                  <span>
                    {revisionPreview.expectedSha256 &&
                    revisionPreview.expectedSha256 === revisionPreview.content.sha256
                      ? `SHA-256 校验一致：${revisionPreview.content.sha256}`
                      : `SHA-256：${revisionPreview.content.sha256}`}
                  </span>
                </div>
                <pre className="resource-full-text resource-builtin-text">
                  {revisionPreview.content.content}
                </pre>
              </>
            )}
          </div>
          <ModalFooter>
            <Button onClick={() => setRevisionPreview(null)}>关闭</Button>
          </ModalFooter>
        </Modal>
      )}
    </div>
  );
}
