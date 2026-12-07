import { memo, useRef, type ReactNode } from 'react';
import MessageActions from '../MessageActions';
import RichMarkdown from '../RichMarkdown';
import { useTranscript } from './context';

/** Native prose stays formatted and complete. Process commentary omits the repeated whole-message copy bar. */
function AssistantText({ text, streaming = false, messageId, actions = true, footerExtra }: { text: string; streaming?: boolean; messageId?: string; historical?: boolean; actions?: boolean; footerExtra?: ReactNode }) {
  const body = useRef<HTMLDivElement>(null);
  const { onQuote, draftActionsDisabled, isBookmarked, onToggleBookmark } = useTranscript();
  const bookmarked = messageId && isBookmarked ? isBookmarked(messageId) : false;
  const toggleBookmark = messageId && onToggleBookmark
    ? () => onToggleBookmark({ messageId, excerpt: text.slice(0, 240), role: 'coordinator' })
    : undefined;
  return <div className={`assistant-text message-content${streaming ? ' streaming' : ''}${actions ? '' : ' process-commentary'}${bookmarked ? ' is-bookmarked' : ''}${footerExtra ? ' has-turn-footer' : ''}`} data-message-id={messageId} data-transcript-anchor={messageId ? `message:${messageId}` : undefined}>
    <div ref={body} className="assistant-message-body"><RichMarkdown text={text}/></div>
    {actions && !streaming && <div className={`message-footer${footerExtra ? ' turn-unified-footer' : ''}`}>
      <MessageActions text={text} bodyRef={body} onQuote={messageId ? onQuote : undefined} draftDisabled={draftActionsDisabled} bookmarked={bookmarked} onToggleBookmark={toggleBookmark}/>
      {footerExtra}
    </div>}
  </div>;
}
export default memo(AssistantText);
