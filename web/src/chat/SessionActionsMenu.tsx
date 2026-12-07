import { useEffect, useRef, useState } from 'react';
import { Check, Copy, Hash, Sparkles, Terminal } from 'lucide-react';
import { publishToast } from '../ui';

export type SessionActionsMenuProps = {
  conversationId?: string | null;
  nativeSessionId?: string | null;
  resumeCommand?: string | null;
  runtimeLabel?: string | null;
  onRegenerateTitle?: () => void;
  compact?: boolean;
};

type CopyTarget = 'conversation' | 'native' | 'resume';

function truncatePreview(value: string, maxChars: number): string {
  const chars = [...value];
  return chars.length > maxChars ? `${chars.slice(0, maxChars).join('')}…` : value;
}

export function SessionActionsMenu({
  conversationId,
  nativeSessionId,
  resumeCommand,
  runtimeLabel,
  onRegenerateTitle,
  compact = false,
}: SessionActionsMenuProps) {
  const [copied, setCopied] = useState<CopyTarget | null>(null);
  const resetTimer = useRef<number | null>(null);

  const convId = conversationId?.trim() || null;
  const nativeId = nativeSessionId?.trim() || null;
  const resumeCmd = resumeCommand?.trim() || null;
  const runtime = runtimeLabel?.trim() || null;

  useEffect(() => () => {
    if (resetTimer.current !== null) {
      window.clearTimeout(resetTimer.current);
      resetTimer.current = null;
    }
  }, []);

  if (!convId && !nativeId && !resumeCmd && !onRegenerateTitle) {
    return null;
  }

  async function handleCopy(target: CopyTarget, value: string, successMessage: string) {
    try {
      if (!navigator.clipboard?.writeText) throw new Error('Clipboard unavailable');
      await navigator.clipboard.writeText(value);
      setCopied(target);
      if (resetTimer.current !== null) window.clearTimeout(resetTimer.current);
      resetTimer.current = window.setTimeout(() => {
        setCopied(current => (current === target ? null : current));
        resetTimer.current = null;
      }, 1800);
      publishToast({
        message: successMessage,
        tone: 'success',
        ...(convId ? { conversationId: convId } : {}),
      });
    } catch {
      publishToast({
        message: '复制失败，请检查剪贴板权限。',
        tone: 'error',
        ...(convId ? { conversationId: convId } : {}),
      });
    }
  }

  const ConvIcon = copied === 'conversation' ? Check : Copy;
  const NativeIcon = copied === 'native' ? Check : Hash;
  const ResumeIcon = copied === 'resume' ? Check : Terminal;
  const nativePreview = nativeId ? truncatePreview(nativeId, 10) : '';

  return (
    <div
      className="session-actions-menu"
      data-compact={compact ? 'true' : 'false'}
      role="group"
      aria-label="对话操作"
    >
      {convId && (
        <button
          type="button"
          className="session-action-item"
          data-copied={copied === 'conversation' ? 'true' : undefined}
          title={convId}
          onClick={() => { void handleCopy('conversation', convId, '已复制对话 ID'); }}
        >
          <ConvIcon
            size={14}
            className={`session-action-icon${copied === 'conversation' ? ' is-copied' : ''}`}
            aria-hidden="true"
          />
          <span className="session-action-label">复制对话 ID</span>
          <span className="session-action-preview">{truncatePreview(convId, 10)}</span>
        </button>
      )}
      {nativeId && (
        <button
          type="button"
          className="session-action-item"
          data-copied={copied === 'native' ? 'true' : undefined}
          title={runtime ? `${runtime} · ${nativeId}` : nativeId}
          onClick={() => { void handleCopy('native', nativeId, '已复制原生会话 ID'); }}
        >
          <NativeIcon
            size={14}
            className={`session-action-icon${copied === 'native' ? ' is-copied' : ''}`}
            aria-hidden="true"
          />
          <span className="session-action-label">复制原生会话 ID</span>
          <span className="session-action-preview">
            {runtime ? `${runtime} · ${nativePreview}` : nativePreview}
          </span>
        </button>
      )}
      {resumeCmd && (
        <button
          type="button"
          className="session-action-item"
          data-copied={copied === 'resume' ? 'true' : undefined}
          title={resumeCmd}
          onClick={() => { void handleCopy('resume', resumeCmd, '已复制终端 Resume 命令'); }}
        >
          <ResumeIcon
            size={14}
            className={`session-action-icon${copied === 'resume' ? ' is-copied' : ''}`}
            aria-hidden="true"
          />
          <span className="session-action-label">复制终端 Resume 命令</span>
          <span className="session-action-preview">{truncatePreview(resumeCmd, 20)}</span>
        </button>
      )}
      {onRegenerateTitle && (
        <button
          type="button"
          className="session-action-item"
          onClick={onRegenerateTitle}
        >
          <Sparkles size={14} className="session-action-icon" aria-hidden="true" />
          <span className="session-action-label">重新生成对话标题</span>
        </button>
      )}
    </div>
  );
}

export default SessionActionsMenu;
