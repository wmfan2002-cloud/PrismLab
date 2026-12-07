import { MessageCircle } from 'lucide-react';
import { Button } from '../ui';
import type { MaterialCommentActor, MaterialCommentAnchor, MaterialCommentEvent, MaterialCommentRoute, MaterialCommentSource } from '../materials/MaterialCommentsTypes';
import type { MaterialRef } from '../materials/types';
import type { AgentInstance, Message } from './types';

type MaterialCommentNotice = {
  kind: 'material_comment_notice'; schema: 1; thread_id: string; thread_version: string; event_id: string;
  action: MaterialCommentEvent['action']; text: string; anchor: MaterialCommentAnchor; excerpt: string | null;
  location_label: string; source: MaterialCommentSource; actor: MaterialCommentActor; route: MaterialCommentRoute;
};
const ACTION: Record<MaterialCommentEvent['action'], string> = {
  comment: '新增评论', reply: '答复评论', suggest_resolve: '建议解决', resolve: '已解决讨论', reopen: '重新打开讨论',
};
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
const nonempty = (value: unknown): value is string => typeof value === 'string' && value.trim().length > 0;
const nullableId = (value: unknown) => value === null || nonempty(value);
const decimal = (value: unknown): value is string => typeof value === 'string' && /^[1-9]\d*$/.test(value);
const reference = (value: unknown): value is MaterialRef => object(value) && nonempty(value.material_id) && decimal(value.version);
const sameReference = (left: MaterialRef, right: MaterialRef) => left.material_id === right.material_id && left.version === right.version;
const origin = (value: unknown) => value === null || object(value) && nonempty(value.task_id) && nullableId(value.run_id) && Number.isInteger(value.revision) && (value.revision as number) > 0;

/** The service checks the saved thread/event first; the browser also checks the original message's routing identity. */
export function materialCommentMessage(message: Message): MaterialCommentNotice | null {
  if (message.author !== 'lab' || message.kind !== 'status' || message.display_text == null) return null;
  try {
    const value: unknown = JSON.parse(message.text);
    if (!object(value) || value.kind !== 'material_comment_notice' || value.schema !== 1 || !nonempty(value.thread_id)
      || !decimal(value.thread_version) || !nonempty(value.event_id) || typeof value.action !== 'string' || !Object.hasOwn(ACTION, value.action)
      || !nonempty(value.text) || !nonempty(value.location_label) || !object(value.source) || !reference(value.source.material)
      || !nonempty(value.source.title) || !nonempty(value.source.project_id) || !nonempty(value.source.conversation_id)
      || !origin(value.source.origin) || !object(value.actor) || !['user', 'coordinator', 'executor'].includes(String(value.actor.role))
      || !nullableId(value.actor.instance_id) || !origin(value.actor.origin) || !decimal(value.actor.at_ms)
      || !object(value.route) || value.route.message_id !== message.id || value.route.recipient !== message.recipient
      || value.route.target_run !== (message.target_run ?? null) || value.actor.instance_id !== message.instance_id
      || !object(value.anchor)) return null;
    const savedOrigin = value.actor.origin ?? value.source.origin;
    if (object(savedOrigin) ? savedOrigin.task_id !== message.task_id || savedOrigin.run_id !== message.run_id : message.task_id !== null || message.run_id !== null) return null;
    if (value.anchor.kind === 'material_version') {
      if (!reference(value.anchor.material) || !sameReference(value.anchor.material, value.source.material) || value.excerpt !== null) return null;
    } else if (value.anchor.kind === 'excerpt') {
      const at = value.anchor.reference;
      if (!object(at) || !reference(at.material) || !sameReference(at.material, value.source.material) || !object(at.owner)
        || at.owner.project_id !== value.source.project_id || at.owner.conversation_id !== value.source.conversation_id || !nonempty(value.excerpt)) return null;
    } else return null;
    return value as MaterialCommentNotice;
  } catch { return null; }
}

export default function MaterialCommentMessage({ notice, instances, onOpen, disabled = false }: {
  notice: MaterialCommentNotice; instances: AgentInstance[]; onOpen?: (material: MaterialRef, threadId: string) => void; disabled?: boolean;
}) {
  const actor = notice.actor.role === 'user' ? '你' : instances.find(item => item.instance_id === notice.actor.instance_id)?.label ?? (notice.actor.role === 'coordinator' ? '主控' : '执行者');
  const timestamp = new Date(Number(notice.actor.at_ms));
  return <section className="material-comment-message" aria-label={`${actor}${ACTION[notice.action]} · ${notice.source.title} v${notice.source.material.version}`}>
    <div className="material-comment-message-heading"><strong>{ACTION[notice.action]}</strong><span>{actor}{Number.isFinite(timestamp.getTime()) && <> · <time dateTime={timestamp.toISOString()}>{timestamp.toLocaleString()}</time></>}</span></div>
    <p className="material-comment-message-source">{notice.source.title} · 保存版本 v{notice.source.material.version} · {notice.location_label}</p>
    {notice.excerpt !== null && <details className="material-comment-message-excerpt"><summary>原文片段</summary><blockquote>{notice.excerpt}</blockquote></details>}
    <p className="material-comment-message-text">{notice.text}</p>
    {onOpen && <Button size="sm" variant="quiet" icon={<MessageCircle size={14}/>} disabled={disabled} onClick={() => onOpen(notice.source.material, notice.thread_id)}>查看评论线程</Button>}
  </section>;
}
