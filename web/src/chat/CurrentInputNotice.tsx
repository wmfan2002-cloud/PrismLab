import type { Message } from './types';
import { useTranscript } from './transcript/context';

export default function CurrentInputNotice({ message }: { message: Message }) {
  const { onQueueCurrentNext, currentNextDisabled } = useTranscript();
  const current = message.current_delivery;
  if (!current) return null;
  const nativePending = current.state !== 'next_turn' && current.state !== 'accepted' && current.state !== 'processed';
  if (!nativePending && !current.coordinator_mirror?.failure) return null;
  return <div className="current-input-receipt" role="status">{current.coordinator_mirror?.failure && <p className="choice-help">主控同步失败；原消息与原生回执分别保留，请在原始记录中核对。</p>}{nativePending && current.rejection_code === -32601 && <p className="choice-help">本次原生进程不支持当前轮投递，消息已保留，可改送下轮。</p>}{nativePending && (current.state === 'uncertain' ? <p className="choice-help">{current.native_receipt === 'accepted' ? '原生已确认收到，执行结果待核对；不会重复送到下轮。' : '原生接收结果待核对，不会重复送到下轮。'}</p> : current.can_send_next && onQueueCurrentNext ? <button type="button" className="button secondary small" disabled={currentNextDisabled} onClick={() => onQueueCurrentNext(message.id)}>改送下轮</button> : null)}</div>;
}
