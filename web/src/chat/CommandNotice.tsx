import { useState } from 'react';
import { Notice, TextButton } from '../ui';
import type { CommandState } from './useCommand';

/**
 * Outcome of a failed command: an uncertain result keeps the frozen request and offers only "重试原请求"; a version
 * conflict keeps the user's input and asks for an explicit reload and review before submitting again.
 */
export default function CommandNotice({ command, onReview, connected = true }: { command: CommandState; onReview?: () => Promise<void>; connected?: boolean }) {
  const [reviewing, setReviewing] = useState(false);
  const [reviewError, setReviewError] = useState('');
  if (!command.error) return null;
  async function review() {
    setReviewing(true); setReviewError('');
    try { await onReview!(); command.clear(); } catch { setReviewError('未能读取最新状态，请恢复连接后再次核对。'); } finally { setReviewing(false); }
  }
  return <Notice tone="error" role="alert" title={command.uncertain ? '尚未确认请求结果' : '操作未完成'}><p>{command.error.message}</p>
    {command.uncertain && <><p>输入已保留。恢复连接后重试原请求，不会生成新的命令编号。</p><TextButton disabled={!connected || command.busy} onClick={() => void command.retry()}>重试原请求</TextButton></>}
    {command.conflict && onReview && <><p>保留了你的输入，请重新载入当前状态并核对后再提交。</p><TextButton disabled={reviewing || !connected} onClick={() => void review()}>{reviewing ? '正在载入…' : '载入最新状态并重新核对'}</TextButton>{reviewError && <p>{reviewError}</p>}</>}
  </Notice>;
}
