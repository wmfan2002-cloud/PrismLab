import { useLayoutEffect, useRef, type ReactNode } from 'react';
import { ArrowUpRight, Check, MessageSquare, RotateCcw } from 'lucide-react';
import type { ApiClient } from '../api';
import { Button, StatusChip } from '../ui';
import TechnicalDetails from '../chat/TechnicalDetails';
import TaskIdentity from '../chat/TaskIdentity';
import { instanceName } from '../chat/labels';
import { messageDeliveryLabel } from '../chat/messageDelivery';
import type { AgentInstance, Message, WorkerCard } from '../chat/types';
import SharedMaterialSource from './SharedMaterialSource';
import { formatMaterialTime, materialAuthorLabel } from './presentation';
import type { MaterialCommentDelivery, MaterialCommentEvent, MaterialCommentRoute, MaterialCommentThreadView } from './MaterialCommentsTypes';

const ACTION = { comment: '评论', reply: '答复', suggest_resolve: '建议解决', resolve: '解决', reopen: '重新打开' };
const REASON = { live_producer: '原生产运行仍在接收', coordinator_copy: '同步原运行项目助手', historical_producer: '原生产运行已结束，交当前项目助手', material_without_run: '处理这份资料', executor_reply: '答复回到当前处理方', thread_status: '同步讨论状态' };

function routeName(route: MaterialCommentRoute, instances: AgentInstance[]) {
  if (route.destination === 'user') return '用户';
  return `${route.destination === 'producer' ? '协作助手' : '项目助手'} · ${instanceName(instances, route.recipient, '名称未记录')}${route.target_run ? ' · 指定运行' : ''}`;
}
function deliveryLabel(delivery: MaterialCommentDelivery) {
  if (delivery.destination === 'user') return '已保留在本对话';
  // 共享标签只读取原消息的投递字段；来源与处理方仍沿各自的保存对象展示。
  return messageDeliveryLabel({
    delivery_applicable: true, delivery: delivery.delivery, recipient: delivery.recipient, target_run: delivery.target_run,
    effective_pending: delivery.delivery_view.effective_pending, retirement: delivery.delivery_view.retirement,
    current_delivery: delivery.delivery_view.current_turn ?? undefined,
  } as Message);
}

function CommentEvent({ event, view, instances }: { event: MaterialCommentEvent; view: MaterialCommentThreadView; instances: AgentInstance[] }) {
  return <section className={`material-comment-event material-comment-event-${event.action}`}>
    <header><strong>{materialAuthorLabel(event.actor, instances)}</strong><span>{ACTION[event.action]}</span><time>{formatMaterialTime(event.actor.at_ms)}</time></header>
    <p className="material-comment-text">{event.text}</p>
    {!!event.routes.length && <ul className="material-comment-routes" aria-label="本次消息处理方与回执">{event.routes.map(route => {
      const delivery = view.deliveries.find(item => item.message_id === route.message_id);
      return <li key={route.message_id}><span><strong>{routeName(route, instances)}</strong><span>{REASON[route.reason]}</span></span><span className={delivery && ['failed', 'reconcile'].includes(delivery.delivery) ? 'material-comment-delivery-warning' : 'material-comment-delivery'}>{delivery ? deliveryLabel(delivery) : '回执读取中'}</span></li>;
    })}</ul>}
    <TechnicalDetails label="评论与消息标识" values={{
      '事件 ID': event.event_id, '作者实例': event.actor.instance_id, '作者原轮次': event.actor.source_turn_id,
      '作者任务': event.actor.origin?.task_id, '作者运行': event.actor.origin?.run_id,
      '作者要求修订': event.actor.origin ? String(event.actor.origin.revision) : null,
      ...Object.fromEntries(event.routes.flatMap((route, index) => [
        [`消息 ${index + 1}`, route.message_id], [`接收者 ${index + 1}`, route.recipient], [`目标运行 ${index + 1}`, route.target_run],
        [`投递轮次 ${index + 1}`, view.deliveries.find(item => item.message_id === route.message_id)?.turn_id],
      ])),
    }}/>
  </section>;
}

export default function MaterialCommentsThread({ api, projectId, view, instances, workers, connected, disabled, focused, focusRequest, visible, onReply, onDecision, onOpenRun, children }: {
  api: ApiClient; projectId: string; view: MaterialCommentThreadView; instances: AgentInstance[]; workers: WorkerCard[];
  connected: boolean; disabled: boolean; focused: boolean; focusRequest?: number; visible: boolean;
  onReply: () => void; onDecision: (action: 'resolve' | 'reopen') => void; onOpenRun?: (taskId: string, runId: string) => void; children?: ReactNode;
}) {
  const { thread } = view; const { source } = thread; const heading = useRef<HTMLHeadingElement>(null);
  const first = thread.events[0]; const rest = thread.events.slice(1); const previous = rest.length > 3 ? rest.slice(0, -3) : [];
  const recent = previous.length ? rest.slice(-3) : rest;
  const localOrigin = source.origin && !source.shared_source && source.project_id === projectId && (!api.conversationId || source.conversation_id === api.conversationId) ? source.origin : null;
  useLayoutEffect(() => {
    if (!visible || !focused) return;
    heading.current?.focus({ preventScroll: true }); heading.current?.scrollIntoView?.({ block: 'nearest' });
  }, [visible, focused, focusRequest]);
  return <article className={`material-comment-thread${focused ? ' material-comment-focused' : ''}`} data-material-comment-thread={thread.thread_id} aria-label={`${thread.location_label}的讨论`}>
    <header className="material-comment-thread-heading"><h5 ref={heading} tabIndex={-1}><MessageSquare size={14}/>{thread.location_label}</h5><StatusChip tone={thread.status === 'open' ? 'amber' : 'muted'}>{thread.status === 'open' ? '待解决' : '已解决'}</StatusChip></header>
    {thread.excerpt !== null ? <details className="material-comment-anchor" open><summary>固定原文 · 保存版 v{source.material.version}</summary><pre tabIndex={0} aria-label="这条评论固定的原文片段">{thread.excerpt}</pre></details> : <p className="material-comment-version-anchor">评论保存版 v{source.material.version}</p>}
    {source.material.version !== view.latest_material_version && <p className="material-comment-old-version">当前资料已有 v{view.latest_material_version}；这条讨论继续对应原保存版 v{source.material.version}。</p>}
    {first && <CommentEvent event={first} view={view} instances={instances}/>}
    {!!previous.length && <details className="material-comment-earlier"><summary>更早的答复与决定 · {previous.length}</summary>{previous.map(event => <CommentEvent key={event.event_id} event={event} view={view} instances={instances}/>)}</details>}
    {recent.map(event => <CommentEvent key={event.event_id} event={event} view={view} instances={instances}/>)}
    <div className="material-comment-thread-actions"><Button size="sm" variant="quiet" icon={<MessageSquare size={14}/>} disabled={disabled || !view.can_reply} onClick={onReply}>答复</Button>{view.can_resolve && <Button size="sm" variant="quiet" icon={thread.status === 'open' ? <Check size={14}/> : <RotateCcw size={14}/>} disabled={disabled} onClick={() => onDecision(thread.status === 'open' ? 'resolve' : 'reopen')}>{thread.status === 'open' ? '解决讨论' : '重新打开'}</Button>}</div>
    {children}
    <details className="material-comment-source"><summary>材料来源与原处理归属</summary><p>{source.title} · v{source.material.version}<span>{materialAuthorLabel(source.author, instances)}</span></p>
      {source.shared_source && <SharedMaterialSource source={source.shared_source}/>}
      {localOrigin && <><TaskIdentity api={api} projectId={projectId} taskId={localOrigin.task_id} runId={localOrigin.run_id} revision={localOrigin.revision} instances={instances} worker={workers.find(worker => worker.task_id === localOrigin.task_id)} connected={connected}/>{localOrigin.run_id && onOpenRun && <Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={disabled} onClick={() => onOpenRun(localOrigin.task_id, localOrigin.run_id!)}>查看原生产运行</Button>}</>}
      <TechnicalDetails label="材料与线程标识" values={{
        '线程 ID': thread.thread_id, '讨论版本': thread.version, '来源项目': source.project_id, '来源对话': source.conversation_id,
        '材料 ID': source.material.material_id, '材料版本': source.material.version, '原任务': source.origin?.task_id,
        '原运行': source.origin?.run_id, '原要求修订': source.origin ? String(source.origin.revision) : null,
        '原生产者实例': source.producer_instance_id, '原生产主控': source.producer_coordinator_id, '已登记内容摘要': source.content_digest,
      }}/>
    </details>
  </article>;
}
