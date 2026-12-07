import { Fragment, isValidElement, useEffect, useMemo, useRef, useState, type ReactElement, type ReactNode } from 'react';
import { BookOpen, History, MessageSquare } from 'lucide-react';
import MaterialCommentsPanel, { type MaterialCommentRequest } from './MaterialCommentsPanel';

type CommentElementProps = {
  request?: MaterialCommentRequest | null;
  focusThreadId?: string | null;
  focusThreadRequest?: number;
};

function splitCommentsChild(nodes: ReactNode): { body: ReactNode; comments: ReactElement<CommentElementProps> | null } {
  let extracted: ReactElement<CommentElementProps> | null = null;
  function walk(node: ReactNode): ReactNode {
    if (Array.isArray(node)) {
      return node.map(item => walk(item));
    }
    if (isValidElement(node)) {
      if (node.type === MaterialCommentsPanel && !extracted) {
        extracted = node as ReactElement<CommentElementProps>;
        return null;
      }
      if (node.type === Fragment) {
        const fragment = node as ReactElement<{ children?: ReactNode }>;
        return <Fragment key={fragment.key}>{walk(fragment.props.children)}</Fragment>;
      }
    }
    return node;
  }
  const body = walk(nodes);
  return { body, comments: extracted };
}

function readObservedCommentCount(root: HTMLElement | null): number | null {
  if (!root) return null;
  const heading = root.querySelector('.material-comments-heading h4');
  const text = heading?.textContent ?? '';
  const match = /评论\s*·\s*(\d+)/.exec(text);
  return match ? Number(match[1]) : null;
}

/** Desktop keeps context (and side-by-side comments tabs when present) alongside the page; compact screens switch the same mounted reading surfaces. */
export default function MaterialReader({
  children,
  context,
  contextLabel = '版本与来源',
  toolbar,
  comments,
  commentCount,
}: {
  children: ReactNode;
  context: ReactNode;
  contextLabel?: string;
  toolbar?: ReactNode;
  comments?: ReactNode;
  commentCount?: number;
}) {
  const [view, setView] = useState<'content' | 'context'>('content');
  const [contextTab, setContextTab] = useState<'comments' | 'provenance'>('comments');
  const [observedCount, setObservedCount] = useState<number | null>(null);
  const commentsHost = useRef<HTMLDivElement>(null);

  const split = useMemo(() => (comments !== undefined ? { body: children, comments: null } : splitCommentsChild(children)), [children, comments]);
  const commentsNode = comments !== undefined ? comments : split.comments;
  const hasComments = commentsNode !== null && commentsNode !== undefined && commentsNode !== false;

  const commentProps = isValidElement<CommentElementProps>(commentsNode) ? commentsNode.props : undefined;
  const requestId = commentProps?.request?.id ?? null;
  const focusThreadId = commentProps?.focusThreadId ?? null;
  const focusThreadRequest = commentProps?.focusThreadRequest ?? 0;
  const lastRequestId = useRef<string | null>(null);
  const lastFocusRequest = useRef<number>(focusThreadRequest);

  useEffect(() => {
    if (!hasComments) return;
    if (requestId && requestId !== lastRequestId.current) {
      lastRequestId.current = requestId;
      setContextTab('comments');
      setView('context');
    }
  }, [hasComments, requestId]);

  useEffect(() => {
    if (!hasComments) return;
    if (focusThreadId && focusThreadRequest !== lastFocusRequest.current) {
      lastFocusRequest.current = focusThreadRequest;
      setContextTab('comments');
      setView('context');
    } else if (focusThreadId) {
      setContextTab('comments');
    }
  }, [hasComments, focusThreadId, focusThreadRequest]);

  useEffect(() => {
    if (!hasComments || commentCount !== undefined) {
      setObservedCount(null);
      return;
    }
    const element = commentsHost.current;
    if (!element) return;
    const sync = () => {
      const next = readObservedCommentCount(element);
      setObservedCount(current => (current === next ? current : next));
    };
    sync();
    const observer = new MutationObserver(sync);
    observer.observe(element, { childList: true, subtree: true, characterData: true });
    return () => observer.disconnect();
  }, [hasComments, commentCount]);

  const resolvedCount = commentCount !== undefined ? commentCount : observedCount;

  return <div className={`material-reader is-reading-${view}${hasComments ? ' has-comments' : ''}`}>
    <div className={`material-reader-toolbar${toolbar ? ' has-actions' : ''}`}>{toolbar}<div className="material-reader-navigation" role="group" aria-label="资料阅读视图">
      <button type="button" aria-pressed={view === 'content'} onClick={() => setView('content')}><BookOpen size={14}/>正文</button>
      <button type="button" aria-pressed={view === 'context'} onClick={() => setView('context')}><History size={14}/>{contextLabel}</button>
    </div></div>
    <div className="material-reader-body">
      <article className="material-reader-page" aria-label="资料正文">{split.body}</article>
      <aside className={`material-reader-context${hasComments ? ' has-tabs' : ''}`} data-context-tab={hasComments ? contextTab : undefined} aria-label={contextLabel}>
        {hasComments ? <>
          <div className="material-context-tabs" role="tablist" aria-label="辅助面板视图">
            <button
              type="button"
              role="tab"
              aria-selected={contextTab === 'comments'}
              onClick={() => setContextTab('comments')}
            >
              <MessageSquare size={14} aria-hidden/>
              <span>评论{resolvedCount !== null ? ` (${resolvedCount})` : ''}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={contextTab === 'provenance'}
              onClick={() => setContextTab('provenance')}
            >
              <History size={14} aria-hidden/>
              <span>{contextLabel}</span>
            </button>
          </div>
          <div ref={commentsHost} className="material-context-panel" role="tabpanel" hidden={contextTab !== 'comments'}>
            {commentsNode}
          </div>
          <div className="material-context-panel" role="tabpanel" hidden={contextTab !== 'provenance'}>
            {context}
          </div>
        </> : <>
          <div className="material-context-heading">{contextLabel}</div>
          {context}
        </>}
      </aside>
    </div>
  </div>;
}
