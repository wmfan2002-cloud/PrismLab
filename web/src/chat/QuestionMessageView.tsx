import { ChevronRight, Forward, MessageSquare, User } from 'lucide-react';
import AgentAvatar from './AgentAvatar';
import { messageDeliveryLabel, messageRetirement } from './messageDelivery';
import MessageActions from './MessageActions';
import MessageRecord from './MessageRecord';
import type { AgentInstance, Message } from './types';
import type { QuestionMessage } from './questionMessages';
import { useDisclosure } from './transcript/context';
import { nativeQuestionStatus } from './nativeQuestion';
import { readableQuestionAnswer } from './nativeQuestionForm';

export default function QuestionMessageView({ message, source, instances, onOpenQuestion, onOpenTask, taskLabel }: {
  message: Message; source: QuestionMessage; instances: AgentInstance[]; onOpenQuestion?: (id: string) => void; onOpenTask?: () => void; taskLabel?: string;
}) {
  const { question, answer, kind } = source;
  const [open, toggle] = useDisclosure(`question-message:${message.id}`);
  const instance = instances.find(item => item.instance_id === message.instance_id);
  const author = message.author === 'user' ? '你' : instance?.label ?? '主控';
  const receiver = instances.find(item => item.instance_id === message.recipient)?.label;
  const cancelled = answer.effective && question.native?.cancelled;
  const answerText = readableQuestionAnswer(answer.text, question.native?.input);
  const retired = messageRetirement(message);
  const delivery = messageDeliveryLabel(message);
  const nativeDelivery = kind === 'answer' && answer.effective ? nativeQuestionStatus(question) : undefined;
  const body = <>
    <div className="answer-question"><MessageSquare size={14} aria-hidden/><span>{question.question}</span></div>
    <div className="message-content plain-text"><p>{cancelled ? '已选择不回答并继续。' : answerText || '（空答复）'}</p></div>
    {nativeDelivery && <p className="choice-help" role="status">{nativeDelivery}</p>}
    <div className="message-footer">
      {!cancelled && <MessageActions text={answerText} label="复制答复"/>}
      {onOpenQuestion && <button type="button" className="text-button" onClick={() => onOpenQuestion(question.id)}>查看问题与答复</button>}
      {onOpenTask && <button type="button" className="text-button" title={taskLabel} aria-label={taskLabel ? `查看任务 · ${taskLabel}` : '查看相关任务'} onClick={onOpenTask}>查看任务</button>}
      <MessageRecord message={message} questionId={question.id}/>
    </div>
  </>;
  if (kind === 'sync') return <article className={`answer-sync delivery-${message.delivery}`} data-transcript-anchor={`message:${message.id}`} role="group" aria-label="答复同步记录">
    <button type="button" className="answer-sync-trigger" aria-expanded={open} onClick={toggle}><Forward size={15} aria-hidden/><strong>答复同步</strong><span>{receiver ? `${retired ? '目标' : '发往'} ${receiver}` : '发往主控'}</span><span className="answer-sync-status">{delivery}</span><ChevronRight size={14} className="answer-sync-chevron" aria-hidden/></button>
    {open && <div className="answer-sync-body">{body}</div>}
  </article>;
  return <article className={`chat-message question-answer ${message.author}`} data-transcript-anchor={`message:${message.id}`} aria-label={`${author}的答复`}>{message.author === 'user' ? <span className="message-avatar"><User size={17} aria-hidden/></span> : <AgentAvatar runtime={instance?.runtime} className="message-avatar"/>}<div className="message-main">
    <header><strong>{author}</strong><span>{answer.effective ? '答复已保存' : '答复未生效'}</span>{delivery && <small>{delivery}{receiver ? ` · ${retired ? '目标' : '发往'} ${receiver}` : ''}</small>}</header>
    {!answer.effective && <p className="answer-late">此答复仅留作记录，没有覆盖生效答案。</p>}{body}
  </div></article>;
}
