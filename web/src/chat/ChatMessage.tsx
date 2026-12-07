import { useRef, type ReactNode } from 'react';
import { BookmarkCheck, CircleDot, Terminal, User } from 'lucide-react';
import MessageActions from './MessageActions';
import AgentAvatar from './AgentAvatar';
import RichMarkdown from './RichMarkdown';
import type { MessageDraftAction } from './messageDraft';
import PrismLabActivityIcon from './transcript/PrismLabActivityIcon';
import { ConversationRefInlineText } from './ConversationRefChip';
import { extractConversationIds, stripReferencedConversationsBlock } from './conversationRefs';

export { safeExternalUrl } from './markdownLinks';

export default function ChatMessage({ author, role, runtime, content, contentView, sourceRecord, statusLabel, quietStatus = false, statusAlert = false, relatedWork, onOpenWork, eventKind, plainText = false, children, anchorKey, messageId, bookmarked = false, onToggleBookmark, onQuote, onReuse, draftDisabled, onFork, forkDisabled }: {
  author: string; role: 'user' | 'coordinator' | 'executor' | 'system'; content: string; statusLabel?: string; quietStatus?: boolean; statusAlert?: boolean | 'warning' | 'danger';
  relatedWork?: string; onOpenWork?: () => void; eventKind?: 'status' | 'tool'; plainText?: boolean; children?: ReactNode; anchorKey?: string; runtime?: string; contentView?: ReactNode; sourceRecord?: ReactNode;
  messageId?: string; bookmarked?: boolean; onToggleBookmark?: () => void;
  onQuote?: MessageDraftAction; onReuse?: MessageDraftAction; draftDisabled?: boolean;
  onFork?: () => void; forkDisabled?: boolean;
}) {
  const Icon = eventKind === 'tool' ? Terminal : eventKind === 'status' ? CircleDot : User;
  const body = useRef<HTMLDivElement>(null);
  const roleLabel = role === 'coordinator' ? '主控' : role === 'executor' ? '执行者' : role === 'system' ? 'Lab' : '';
  const quietDeliveryTitle = quietStatus && statusLabel ? statusLabel : undefined;
  const statusClass = statusAlert
    ? (statusAlert === 'danger' ? 'delivery-alert is-danger' : 'delivery-alert')
    : undefined;
  const avatar = role === 'system'
    ? <span className={eventKind ? 'event-marker event-marker-prism' : 'message-avatar message-avatar-prism'} aria-hidden><PrismLabActivityIcon size={eventKind ? 14 : 16}/></span>
    : !eventKind && (role === 'coordinator' || role === 'executor')
      ? <AgentAvatar runtime={runtime} className="message-avatar"/>
      : <span className={eventKind ? 'event-marker' : 'message-avatar'} aria-hidden><Icon size={eventKind ? 14 : 16}/></span>;
  const cleanContent = role === 'user' && !plainText
    ? (stripReferencedConversationsBlock(content) || content)
    : content;
  const fallbackUserConversationView = !contentView && !plainText && role === 'user' && extractConversationIds(cleanContent).length > 0
    ? <ConversationRefInlineText text={cleanContent}/>
    : undefined;
  return <article className={`${eventKind ? 'chat-event' : 'chat-message'} ${role}${bookmarked ? ' is-bookmarked' : ''}`} data-message-id={messageId} data-delivery-status={quietDeliveryTitle} aria-label={`${author}的${eventKind ? '记录' : '消息'}`} aria-description={quietDeliveryTitle}>{avatar}<div className="message-main"><header><strong>{author}</strong>{!eventKind && roleLabel && !author.includes(roleLabel) && <span>{roleLabel}</span>}{bookmarked && <span className="message-bookmark-badge"><BookmarkCheck size={11} aria-hidden="true"/>已收藏</span>}{statusLabel && !quietStatus && <small className={statusClass}>{statusLabel}</small>}</header>{cleanContent && <div ref={body} className={`message-content ${plainText || role === 'user' ? 'plain-text' : ''}`} data-transcript-anchor={anchorKey} title={quietDeliveryTitle}>
    {contentView ?? fallbackUserConversationView ?? (plainText || role === 'user' ? <p>{cleanContent}</p> : <RichMarkdown text={cleanContent}/>)}
  </div>}{children}{(!eventKind && cleanContent || onOpenWork || sourceRecord) && <div className="message-footer">{!eventKind && <MessageActions text={cleanContent} bodyRef={body} onQuote={onQuote} onReuse={onReuse} draftDisabled={draftDisabled} bookmarked={bookmarked} onToggleBookmark={onToggleBookmark} onFork={onFork} forkDisabled={forkDisabled}/>} {onOpenWork && <button className="text-button message-task-link" onClick={onOpenWork}>{relatedWork ? `查看任务 · ${relatedWork}` : '查看相关任务'}</button>}{sourceRecord}</div>}</div></article>;
}
