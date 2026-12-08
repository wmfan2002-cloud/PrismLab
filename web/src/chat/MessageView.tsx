import { createContext, useContext, useEffect, useMemo, useRef, useState } from 'react';
import ChatMessage from './ChatMessage';
import MessageRecord from './MessageRecord';
import CurrentInputNotice from './CurrentInputNotice';
import SubmissionMessage, { submissionMessage } from './SubmissionMessage';
import AssignmentMessage, { assignmentMessage } from './AssignmentMessage';
import MaterialCommentMessage, { materialCommentMessage } from './MaterialCommentMessage';
import ModelSwitchDivider, { parseModelSwitchMessage } from './ModelSwitchDivider';
import ResourceRoutingMessage, { resourceRoutingMessage } from './ResourceRoutingMessage';
import QuestionPromptCard, { questionPromptMessage } from './QuestionPromptCard';
import type { AgentInstance, Message } from './types';
import { MessageEvidence, MessageFiles, type EnrichedFileReference } from '../evidence/EvidenceReferences';
import { hasInlineCitations, MessageInlineCitationText } from '../evidence/MessageEvidence';
import { isImageAttachment } from '../evidence/AttachmentPreviewCards';
import { useTranscript } from './transcript/context';
import { isDeliveryAlert, messageDeliveryLabel, messageRetirement } from './messageDelivery';
import ConversationRefChip, { ConversationRefInlineText } from './ConversationRefChip';
import { extractConversationIds, stripReferencedConversationsBlock } from './conversationRefs';

export { DELIVERY, isDeliveryAlert, unsettledDelivery } from './messageDelivery';

/** Optional authenticated loader for sent workspace image thumbnails (resolved to safe `blob:` / `data:` / same-origin URL). */
export type WorkspaceImageLoader = (path: string) => Promise<string | null>;
export const WorkspaceImageLoaderContext = createContext<WorkspaceImageLoader | undefined>(undefined);

function MessageFileAttachments({
  values,
  loadWorkspaceImage,
}: {
  values?: ReadonlyArray<EnrichedFileReference>;
  loadWorkspaceImage?: WorkspaceImageLoader;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(() => typeof IntersectionObserver === 'undefined');
  const [previews, setPreviews] = useState<Record<string, string | null>>({});

  useEffect(() => {
    setPreviews({});
  }, [loadWorkspaceImage]);

  useEffect(() => {
    if (visible || !values?.length) return;
    const node = containerRef.current;
    if (!node || typeof IntersectionObserver === 'undefined') {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(
      entries => {
        if (entries.some(entry => entry.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: '200px' },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [visible, values?.length]);

  const imagePathsKey = useMemo(() => {
    if (!values?.length) return '';
    const unique: string[] = [];
    for (const item of values) {
      if (!item.previewUrl && item.line === undefined && isImageAttachment(item.path, item.mime) && !unique.includes(item.path)) {
        unique.push(item.path);
      }
    }
    return unique.join('\0');
  }, [values]);

  useEffect(() => {
    if (!visible || !loadWorkspaceImage || !imagePathsKey) return;
    const paths = imagePathsKey.split('\0').filter(Boolean);
    const pending = paths.filter(path => !(path in previews));
    if (!pending.length) return;
    let active = true;
    for (const path of pending) {
      void loadWorkspaceImage(path).then(
        url => {
          if (!active) return;
          setPreviews(current => (path in current ? current : { ...current, [path]: url ?? null }));
        },
        () => {
          if (!active) return;
          setPreviews(current => (path in current ? current : { ...current, [path]: null }));
        },
      );
    }
    return () => { active = false; };
  }, [visible, loadWorkspaceImage, imagePathsKey, previews]);

  const enriched = useMemo<ReadonlyArray<EnrichedFileReference> | undefined>(() => {
    if (!values?.length) return values;
    return values.map(item => {
      if (item.previewUrl) return item;
      const loaded = previews[item.path];
      return loaded ? { ...item, previewUrl: loaded } : item;
    });
  }, [values, previews]);

  if (!enriched?.length) return null;
  return <div ref={containerRef} className="message-file-attachments"><MessageFiles values={enriched}/></div>;
}

/** A registered Lab continuation keeps its input-handling facts visible; its frozen task context opens on demand. */
function leadRetryContext(message: Message) {
  if (message.author !== 'lab' || message.kind !== 'status' || !message.id.startsWith('lead-retry-')) return null;
  const text = message.display_text ?? message.text;
  const cut = text.indexOf('\n已登记任务状态（awaiting_review 和 open_questions 仍需处理）：');
  return cut < 0 ? null : { summary: text.slice(0, cut), context: text.slice(cut + 1) };
}

/** Collapse historical and new recovery handoff dumps into a 1-line summary with expandable raw details. */
function recoveryHandoffNotice(message: Message) {
  if (message.author !== 'lab' || message.kind !== 'status') return null;
  const raw = message.text;
  const matches =
    message.id.endsWith('-recovery-handoff')
    || message.id.endsWith('-handoff')
    || raw.startsWith('用户已确认旧进程停止')
    || raw.includes('本对话已保存的历史摘录');
  if (!matches) return null;
  return {
    summary: raw.includes('NewCoordinatorSession')
      ? '已新建原生会话并衔接上下文'
      : '已恢复原生会话，历史记录已保留',
    detail: raw,
  };
}

/** Only a projected synthetic user dispatch lends its saved assignment body to the record disclosure. */
function directAssignmentRecord(message: Message) {
  const prefix = 'user-dispatch-'; const suffix = '-assignment';
  if (message.author !== 'user' || message.kind !== 'text' || message.display_text == null || !message.task_id || !message.run_id
    || message.target_run !== undefined && message.target_run !== message.run_id
    || !message.id.startsWith(prefix) || !message.id.endsWith(suffix) || message.id.length <= prefix.length + suffix.length) return false;
  try {
    const value: unknown = JSON.parse(message.text);
    if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
    const assignment = value as Record<string, unknown>;
    return assignment.task === message.task_id && assignment.run === message.run_id;
  } catch { return false; }
}

export default function MessageView({ message, instances, taskLabel, onOpenTask, onOpenOutputs, loadWorkspaceImage }: {
  message: Message; instances: AgentInstance[]; taskLabel?: string; onOpenTask?: () => void; onOpenOutputs?: () => void; loadWorkspaceImage?: WorkspaceImageLoader;
}) {
  const { onQuote, onReuse, draftActionsDisabled, onOpenMaterialComment, fileActionsDisabled, isBookmarked, onToggleBookmark } = useTranscript();
  const contextImageLoader = useContext(WorkspaceImageLoaderContext);
  const imageLoader = loadWorkspaceImage ?? contextImageLoader;
  const instance = instances.find(item => item.instance_id === message.instance_id);
  const author = message.author === 'user' ? '你' : message.author === 'lab' ? (instance ? `Lab · ${instance.label}` : 'Lab') : instance?.label ?? (message.author === 'coordinator' ? '主控' : '执行者');
  const projected = message.display_text !== null && message.display_text !== undefined;
  const diagnostic = message.author === 'lab' && message.kind === 'status' && message.text === 'native_stderr_output';
  const text = diagnostic ? '原生运行时产生诊断输出' : message.text;
  const recipient = instances.find(item => item.instance_id === message.recipient);
  const modelSwitch = parseModelSwitchMessage(message);
  if (modelSwitch) {
    return (
      <ModelSwitchDivider
        kind={modelSwitch.kind}
        text={modelSwitch.text}
        runtime={modelSwitch.runtime ?? instance?.runtime ?? recipient?.runtime}
        anchorKey={`message:${message.id}`}
      />
    );
  }
  const label = messageDeliveryLabel(message);
  const delivery = label ? `${label}${recipient ? ` · ${messageRetirement(message) ? '目标' : '发往'} ${recipient.label}` : ''}` : undefined;
  const deliveryAlert = isDeliveryAlert(message);
  const deliveryDanger = deliveryAlert && (
    (message.current_delivery && message.current_delivery.state !== 'next_turn')
      ? message.current_delivery.state === 'rejected'
      : message.delivery === 'failed'
  );
  // A dispatch and a returned result are one line each in the conversation; their full content unfolds in place.
  const assignment = assignmentMessage(message);
  if (assignment) return <AssignmentMessage assignment={assignment} recipient={recipient} anchorKey={`message:${message.id}`} onOpenTask={onOpenTask} delivery={deliveryAlert ? label : undefined}/>;
  const submission = submissionMessage(message);
  if (submission) return <SubmissionMessage submission={submission} author={instance} messageId={message.id} anchorKey={`message:${message.id}`} onOpenTask={onOpenTask} onOpenOutputs={message.task_id && message.run_id ? onOpenOutputs : undefined}/>;
  const resourceRouting = resourceRoutingMessage(message);
  if (resourceRouting) return <ResourceRoutingMessage messageId={message.id} value={resourceRouting} recipientLabel={recipient?.label} taskLabel={taskLabel} onOpenTask={onOpenTask}/>;
  const questionPrompt = questionPromptMessage(message);
  if (questionPrompt && (questionPrompt.hasStructuredFields || !projected)) {
    return <QuestionPromptCard message={message} prompt={questionPrompt} instances={instances} taskLabel={taskLabel} onOpenTask={onOpenTask}/>;
  }
  const comment = materialCommentMessage(message);
  const ordinaryText = !comment && message.kind === 'text' && message.author !== 'lab';
  const quietDelivery = Boolean(delivery) && !deliveryAlert;
  const continuation = leadRetryContext(message);
  const recoveryNotice = !continuation ? recoveryHandoffNotice(message) : null;
  const contentView = comment
    ? <MaterialCommentMessage notice={comment} instances={instances} onOpen={onOpenMaterialComment} disabled={fileActionsDisabled}/>
    : continuation
      ? <><p>{continuation.summary}</p><details className="technical-details lead-retry-context"><summary>继续时的任务快照</summary><pre tabIndex={0} aria-label="自动继续时的已登记任务状态">{continuation.context}</pre></details></>
      : recoveryNotice
        ? <><p>{recoveryNotice.summary}</p><details className="technical-details lead-retry-context"><summary>查看恢复详情</summary><pre tabIndex={0}>{recoveryNotice.detail}</pre></details></>
        : undefined;
  const localTask = message.task_id && !(comment?.source.shared_source && !comment.actor.origin);
  const role = message.author === 'lab' ? 'system' : message.author;
  const rawDisplayContent = message.display_text ?? text;
  const strippedUserContent = ordinaryText && message.author === 'user'
    ? stripReferencedConversationsBlock(rawDisplayContent)
    : rawDisplayContent;
  const displayContent = strippedUserContent || rawDisplayContent;
  const conversationRefIds = ordinaryText && message.author === 'user'
    ? extractConversationIds(displayContent)
    : [];
  const inlineCitationView = !contentView && ordinaryText && message.author === 'user' && hasInlineCitations(displayContent, message.evidence_refs)
    ? <MessageInlineCitationText text={displayContent} evidenceRefs={message.evidence_refs!}/>
    : undefined;
  const inlineConversationView = !contentView && !inlineCitationView && conversationRefIds.length > 0
    ? <ConversationRefInlineText text={displayContent}/>
    : undefined;
  const resolvedContentView = contentView ?? inlineCitationView ?? inlineConversationView;
  const isUserMessage = message.author === 'user';
  const bookmarked = !isUserMessage && isBookmarked ? isBookmarked(message.id) : false;
  const toggleBookmark = ordinaryText && !isUserMessage && onToggleBookmark
    ? () => onToggleBookmark({ messageId: message.id, excerpt: displayContent.slice(0, 240), role })
    : undefined;
  return <ChatMessage messageId={message.id} bookmarked={bookmarked} onToggleBookmark={toggleBookmark} anchorKey={`message:${message.id}`} author={comment ? '材料讨论' : author} runtime={instance?.runtime} role={role} content={displayContent} contentView={resolvedContentView} sourceRecord={comment || directAssignmentRecord(message) || message.current_delivery ? <MessageRecord message={message}/> : undefined} plainText={!!continuation || !!recoveryNotice || projected || message.kind === 'tool'} eventKind={message.kind === 'status' || message.kind === 'tool' ? message.kind : undefined} statusLabel={delivery} quietStatus={quietDelivery} statusAlert={deliveryAlert ? (deliveryDanger ? 'danger' : 'warning') : false} relatedWork={taskLabel} onOpenWork={localTask ? onOpenTask : undefined} onQuote={ordinaryText ? onQuote : undefined} onReuse={ordinaryText && isUserMessage ? onReuse : undefined} draftDisabled={draftActionsDisabled}><CurrentInputNotice message={message}/>{!!message.member_refs?.length && <div className="message-meta-pills message-mentions" aria-label="点名执行者" title="你点名的执行者，主控据此分工">{message.member_refs.map(item => <span key={item.instance_id} className="message-meta-pill message-mention-pill">@{item.label}</span>)}</div>}{!!inlineCitationView && conversationRefIds.length > 0 && <div className="message-meta-pills message-conversation-refs" aria-label="引用的站内对话">{conversationRefIds.map(conversationId => <ConversationRefChip key={conversationId} conversationId={conversationId} inline/>)}</div>}<MessageFileAttachments values={message.file_refs} loadWorkspaceImage={imageLoader}/><MessageEvidence values={message.evidence_refs}/>{!!message.resource_refs?.length && <div className="message-meta-pills message-resources" aria-label="资源提议">{message.resource_refs.map((item, index) => <span key={`${item.kind ?? 'resource'}:${item.name}:${item.version ?? ''}:${index}`} className="message-meta-pill message-resource-pill">{item.name}{item.version ? ` v${item.version}` : ' · 原生'}</span>)}</div>}</ChatMessage>;
}
