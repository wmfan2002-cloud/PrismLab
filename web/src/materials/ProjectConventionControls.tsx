import { useEffect, useState } from 'react';
import { BookMarked, Check, RefreshCw } from 'lucide-react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button, InlineLoading, StatusChip } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import type { AgentInstance } from '../chat/types';
import { formatBytes, formatMaterialTime, isProjectConvention, materialAuthorLabel } from './presentation';
import type { MaterialRef, MaterialView } from './types';
import type { ProjectConventionState } from './useProjectConventions';

type Decision = { kind: 'adopt'; expected: string | null } | { kind: 'clear'; expected: string };

/** A save, an exact-version adoption, and publication are separate visible actions. */
export default function ProjectConventionControls({ api, projectId, material, conventions, connected, disabled = false, instances = [], onOpenMaterial, onFailure, onLockedChange }: {
  api: ApiClient; projectId: string; material: MaterialView; conventions: ProjectConventionState; connected: boolean; disabled?: boolean;
  instances?: AgentInstance[]; onOpenMaterial?: (reference: MaterialRef) => void; onFailure: (error: ApiError) => void; onLockedChange?: (locked: boolean) => void;
}) {
  const [decision, setDecision] = useState<Decision | null>(null); const [feedback, setFeedback] = useState('');
  const command = useCommand(onFailure); const apiRef = useLatest(api); const stateRef = useLatest(conventions);
  const item = conventions.data?.items.find(item => item.material_id === material.material_id); const current = item?.adoption;
  const proposal = isProjectConvention(material.category); const adopted = current?.material.version === material.version;
  const full = !current && !!conventions.data && conventions.data.adopted_count >= conventions.data.max_conventions;
  const adoptionIssue = material.kind !== 'markdown' ? '采用约定需要 Markdown 正文；文件与链接可在约定中作为依据引用。'
    : /^\d+$/.test(material.content.byte_length) && BigInt(material.content.byte_length) > 16384n ? '可采用的每份约定正文最多 16 KiB，请按适用事项拆分为独立保存版本。' : null;
  const nextBytes = conventions.data && /^\d+$/.test(material.content.byte_length) ? BigInt(conventions.data.adopted_utf8_bytes) + BigInt(material.content.byte_length) - BigInt(item?.adopted_utf8_bytes ?? 0) : null;
  const capacityIssue = nextBytes !== null && conventions.data && nextBytes > BigInt(conventions.data.max_adopted_utf8_bytes)
    ? `采用此版后约定正文共 ${formatBytes(String(nextBytes))}，超过 ${formatBytes(String(conventions.data.max_adopted_utf8_bytes))}。先停用不再需要的约定，或精简提案。` : null;
  useEffect(() => { onLockedChange?.(command.locked); return () => onLockedChange?.(false); }, [command.locked, onLockedChange]);
  if (!api.conversationId || (!proposal && !current && !feedback)) return null;
  function choose(next: Decision) { if (!disabled && !command.locked) { command.clear(); setFeedback(''); setDecision(next); } }
  function submit() {
    if (!decision || !connected || disabled || command.locked || command.conflict || !api.conversationId || decision.kind === 'adopt' && (adoptionIssue || capacityIssue || full)) return;
    const client = apiRef.current.forConversation(projectId, api.conversationId).knowledge(projectId);
    const body = { command_id: newId('convention-decision'), material_id: material.material_id,
      expected_adopted_version: decision.expected, change_note: '' };
    if (decision.kind === 'adopt') {
      const request = { ...body, version: material.version };
      command.execute(() => client.adopt(request), result => {
        stateRef.current.accept(result.conventions); setDecision(null); setFeedback(`本对话已采用 v${result.adoption.material.version}。`);
      });
    } else {
      const request = { ...body, expected_adopted_version: decision.expected };
      command.execute(() => client.clear(request), result => {
        stateRef.current.accept(result.conventions); setDecision(null); setFeedback(`已停止沿用 v${request.expected_adopted_version}。`);
      });
    }
  }
  const unavailable = !connected || disabled || command.locked || !conventions.data || !!conventions.error;
  return <section className="project-convention-controls" aria-label="项目约定采用状态">
    <div className="project-convention-heading"><BookMarked size={14}/><strong>本对话项目约定</strong><StatusChip tone={adopted ? 'green' : 'neutral'}>{adopted ? `已采用 v${material.version}` : proposal ? `v${material.version} 待采用` : current ? `仍沿用 v${current.material.version}` : '已停止沿用'}</StatusChip></div>
    {current ? <p>{adopted ? '后续获准输入沿用这个保存版本。' : <>当前沿用 <strong>v{current.material.version}</strong>。{onOpenMaterial && <Button size="sm" variant="quiet" disabled={disabled || command.locked} onClick={() => onOpenMaterial(current.material)}>查看采用版</Button>}</>}<span className="project-convention-decision-source">{materialAuthorLabel(current.adopted_by, instances)} · {formatMaterialTime(current.adopted_at_ms)} 采用</span></p> : <p>采用确切保存版本后，本对话后续获准输入会沿用；新保存版本仍是提案。</p>}
    {conventions.loading && !conventions.data && <InlineLoading>正在读取采用状态…</InlineLoading>}
    {conventions.error && <ErrorNotice compact tone="warning" summary="采用状态读取失败，请重试。" detail={conventions.error}><Button size="sm" icon={<RefreshCw size={14}/>} disabled={!connected || conventions.loading || command.locked} onClick={() => void conventions.refresh().catch(() => {})}>重新读取</Button></ErrorNotice>}
    {feedback && <p className="project-convention-feedback" role="status"><Check size={14}/>{feedback}</p>}
    {proposal && adoptionIssue && <p className="choice-help">{adoptionIssue}</p>}
    {proposal && !adoptionIssue && capacityIssue && <p className="choice-help">{capacityIssue}</p>}
    {!decision ? <div className="project-convention-actions">{proposal && !adopted && <Button size="sm" variant="primary" disabled={unavailable || full || !!adoptionIssue || !!capacityIssue} onClick={() => choose({ kind: 'adopt', expected: current?.material.version ?? null })}>采用 v{material.version}</Button>}{current && <Button size="sm" variant="quiet" disabled={unavailable} onClick={() => choose({ kind: 'clear', expected: current.material.version })}>停止沿用 v{current.material.version}</Button>}{full && <span className="choice-help">已采用 {conventions.data!.max_conventions} 份；先停用不再需要的约定。</span>}</div>
      : <div className="project-convention-confirmation"><p>{decision.kind === 'adopt' ? <>将 <strong>v{material.version}</strong> 设为本对话采用版{decision.expected && <>，替换 v{decision.expected}</>}。</> : <>停止把 <strong>v{decision.expected}</strong> 加入后续输入；保存版本与既有运行记录保留。</>}</p><CommandNotice command={command} connected={connected} onReview={async () => { await conventions.refresh(); setDecision(null); }}/><div className="project-convention-actions"><Button size="sm" disabled={command.locked} onClick={() => { setDecision(null); command.clear(); }}>暂不更改</Button><Button size="sm" variant={decision.kind === 'adopt' ? 'primary' : 'secondary'} busy={command.busy} disabled={!connected || disabled || command.locked || command.conflict || decision.kind === 'adopt' && (!!adoptionIssue || !!capacityIssue || full)} onClick={submit}>{decision.kind === 'adopt' ? `确认采用 v${material.version}` : `确认停止沿用 v${decision.expected}`}</Button></div></div>}
  </section>;
}
