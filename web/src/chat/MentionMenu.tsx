import AgentAvatar from './AgentAvatar';
import type { MentionTeamStatus } from './mentions';
import type { TeamMember } from './types';
import { ErrorDetail } from '../ui';
import { FileText, MessageSquare } from 'lucide-react';
import type { WorkspaceFileMatch } from '../files/types';
import type { ConversationRefCandidate } from './conversationRefs';

export type MentionMenuKind = 'members' | 'files' | 'conversations';

/** The member's most relevant condition for a pick, or nothing when it is simply ready. */
function memberState(member: TeamMember): { text: string; warn?: boolean } | null {
  if (member.active_runs > 0) return { text: `${!member.available ? '暂不可用 · ' : ''}${member.active_runs} 项进行中`, warn: !member.available };
  if (member.coordinates) return { text: member.available ? '主控 · 分身执行' : '主控 · 暂不可用', warn: !member.available };
  if (!member.available) return { text: '暂不可用', warn: true };
  if (member.active_runs > 0) return { text: `${member.active_runs} 项进行中` };
  if (member.recent_failure) return { text: '刚失败', warn: true };
  if (member.login?.state === 'logged_out') return { text: '未登录', warn: true };
  if (member.check_notice) return { text: '检测待确认' };
  if (member.response_seconds !== undefined && member.response_seconds >= 45) return { text: `回复约 ${member.response_seconds} 秒`, warn: true };
  return null;
}

const TAB_LABELS: Record<MentionMenuKind, string> = {
  members: '执行者',
  files: '文件',
  conversations: '对话',
};

const MENU_CAPTIONS: Record<MentionMenuKind, string> = {
  members: '点名执行者',
  files: '引用文件',
  conversations: '引用站内对话',
};

/**
 * The @ menu above the composer: the conversation's current team, workspace files, and optional internal
 * conversations. The textarea keeps focus and drives the active row through `aria-activedescendant`;
 * a press on a row never takes focus away.
 */
export default function MentionMenu({ id, status, total, options, active, onPick, onActive, kind = 'members', onKind, files, onPickFile, conversations, onPickConversation, showMembers = true }: {
  id: string; status: MentionTeamStatus; total: number; options: TeamMember[]; active: number;
  onPick: (member: TeamMember) => void; onActive: (index: number) => void;
  kind?: MentionMenuKind; onKind?: (kind: MentionMenuKind) => void;
  files?: { items: WorkspaceFileMatch[]; status: 'loading' | 'ready' | 'error'; error?: string; errorDetail?: string; truncated?: boolean; onRetry?: () => void };
  onPickFile?: (file: WorkspaceFileMatch) => void;
  conversations?: { items: readonly ConversationRefCandidate[]; total: number; currentProjectId?: string };
  onPickConversation?: (conversation: ConversationRefCandidate) => void;
  showMembers?: boolean;
}) {
  const empty = status === 'unstarted' ? '发送第一条消息后可点名'
    : status === 'loading' ? '正在载入团队…'
    : status === 'error' ? '团队没有载入，请重试。'
    : total === 0 ? '还没有可用的执行者'
    : options.length === 0 ? '没有匹配的执行者' : null;
  const tabs: MentionMenuKind[] = [];
  if (showMembers) tabs.push('members');
  if (files) tabs.push('files');
  if (conversations) tabs.push('conversations');
  const hasAnyOptions = options.length > 0 || (files?.items.length ?? 0) > 0 || (conversations?.items.length ?? 0) > 0;

  return <div className="mention-anchor">
    <div className="mention-menu">
      {tabs.length > 1 && onKind && <div className="mention-kind-tabs" role="tablist" aria-label="引用类型">{tabs.map(value => <button type="button" role="tab" key={value} aria-selected={kind === value} tabIndex={-1} onMouseDown={event => event.preventDefault()} onClick={() => onKind(value)}>{TAB_LABELS[value]}</button>)}</div>}
      <p className="mention-menu-caption" aria-hidden="true">{MENU_CAPTIONS[kind]}</p>
      {kind === 'members' && options.length > 0 && <ul role="listbox" id={`${id}-mentions`} aria-label="点名执行者">
        {options.map((member, index) => {
          const state = memberState(member);
          return <li key={member.instance_id} role="option" id={`${id}-mention-${index}`} aria-selected={index === active} aria-disabled={!member.available}
            className={`mention-option${index === active ? ' active' : ''}${member.available ? '' : ' unavailable'}`}
            onMouseDown={event => event.preventDefault()} onClick={() => { if (member.available) onPick(member); }} onMouseEnter={() => { if (member.available) onActive(index); }}>
            <AgentAvatar runtime={member.runtime}/>
            <span className="mention-option-text"><strong title={member.label}>{member.label}</strong>{member.model && <small>{member.model}</small>}</span>
            {state && <em className={state.warn ? 'warn' : undefined} title={member.recent_failure && state.text === '刚失败' ? member.recent_failure : state.text === '检测待确认' ? member.check_notice : undefined}>{state.text}</em>}
          </li>;
        })}
      </ul>}
      {kind === 'members' && empty && <p className="mention-menu-empty" role="status">{empty}</p>}
      {kind === 'files' && files && <>{files.status === 'ready' && files.items.length > 0 && <ul role="listbox" id={`${id}-mentions`} aria-label="引用文件">{files.items.map((file, index) => <li role="option" key={`${file.path}:${file.line ?? ''}`} id={`${id}-mention-${index}`} aria-selected={index === active} className={`mention-option${index === active ? ' active' : ''}`} onMouseDown={event => event.preventDefault()} onMouseEnter={() => onActive(index)} onClick={() => onPickFile?.(file)}><FileText size={14} strokeWidth={1.75} aria-hidden/><span className="mention-option-text"><strong title={file.path}>{file.path}</strong>{(file.preview || file.line) && <small>{file.line ? `第 ${file.line} 行 · ` : ''}{file.preview}</small>}</span></li>)}</ul>}
        {files.status !== 'ready' || !files.items.length ? <div className="mention-menu-empty" role="status">{files.status === 'loading' ? '正在查找文件…' : files.status === 'error' ? <><span>{files.error ?? '文件列表没有载入，请重试。'}</span>{files.onRetry && <button type="button" className="text-button" onMouseDown={event => event.preventDefault()} onClick={files.onRetry}>重试</button>}<ErrorDetail text={files.errorDetail} summary={files.error}/></> : '没有匹配的文件。'}</div> : files.truncated && <p className="mention-menu-empty">还有更多文件，输入关键词筛选</p>}</>}
      {kind === 'conversations' && conversations && <>
        {conversations.items.length > 0 ? <ul role="listbox" id={`${id}-mentions`} aria-label="引用站内对话">
          {conversations.items.map((item, index) => {
            const title = item.name?.trim() || '未命名对话';
            const showProject = Boolean(
              item.projectName
                && (!conversations.currentProjectId || (item.projectId && item.projectId !== conversations.currentProjectId)),
            );
            return <li key={item.conversationId} role="option" id={`${id}-mention-${index}`} aria-selected={index === active}
              className={`mention-option${index === active ? ' active' : ''}`}
              onMouseDown={event => event.preventDefault()} onMouseEnter={() => onActive(index)} onClick={() => onPickConversation?.(item)}>
              {item.coordinatorRuntime ? <AgentAvatar runtime={item.coordinatorRuntime}/> : <MessageSquare size={14} strokeWidth={1.75} aria-hidden="true"/>}
              <span className="mention-option-text">
                <strong title={title}>{title}</strong>
                <small>
                  {showProject ? `${item.projectName} · ` : ''}
                  <span className="mention-option-conv-id">{item.conversationId}</span>
                </small>
              </span>
            </li>;
          })}
        </ul> : <p className="mention-menu-empty" role="status">{conversations.total === 0 ? '暂无可引用的其他对话' : '没有匹配的站内对话'}</p>}
      </>}
      <span className="sr-only" aria-live="polite">{hasAnyOptions ? '↑↓ 选择，Enter 或 Tab 确认，Esc 关闭' : ''}</span>
    </div>
  </div>;
}
