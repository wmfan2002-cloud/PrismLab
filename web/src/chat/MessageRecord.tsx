import MessageActions from './MessageActions';
import type { Message } from './types';
import { useDisclosure } from './transcript/context';

/** The saved body and exact routing identity, separate from readable copy and draft actions. */
export default function MessageRecord({ message, questionId }: { message: Message; questionId?: string }) {
  const [open, toggle] = useDisclosure(`message-record:${message.id}`);
  const current = message.current_delivery;
  const entries = Object.entries({ '问题 ID': questionId, '消息 ID': message.id, '任务 ID': message.task_id, '运行 ID': message.run_id, '目标运行 ID': message.target_run, '接收者 ID': message.recipient, '原投递状态': message.delivery,
    '所选当前轮': current?.target.turn_id, '当前轮原生会话': current?.target.session_id, '当前轮启动尝试': current?.target.attempt_id, '原生活动轮': current?.target.native_turn_id,
    '独立写入 ID': current?.write_id == null ? undefined : String(current.write_id), '写入回执': current ? current.write_receipt ?? '待回执' : undefined, '原生接受回执': current ? current.native_receipt ?? '待回执' : undefined,
    '原生拒绝码': current?.rejection_code == null ? undefined : String(current.rejection_code),
    '主控同步消息 ID': current?.coordinator_mirror?.message_id, '主控同步投递状态': current?.coordinator_mirror?.delivery ?? undefined,
    '主控同步失败原因': current?.coordinator_mirror?.failure ?? undefined,
    '回执观察时间': current?.observed_at_ms == null ? undefined : new Date(current.observed_at_ms).toLocaleString(),
  }).filter((entry): entry is [string, string] => typeof entry[1] === 'string');
  return <div className="message-record"><button type="button" className="text-button" aria-expanded={open} onClick={toggle}>原始记录</button>{open && <div className="message-record-body"><dl>{entries.map(([label, value]) => <div key={label}><dt>{label}</dt><dd><code>{value}</code></dd></div>)}</dl><pre tabIndex={0} aria-label="原始消息正文">{message.text}</pre><MessageActions text={message.text} label="复制原始记录"/></div>}</div>;
}
