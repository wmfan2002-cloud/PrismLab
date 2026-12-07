import type { CurrentInputView, Message, MessageRetirement } from '../chat/types';
import { evidenceKey, type MaterialEvidenceRef } from '../evidence/types';
import type { MaterialAuthor, MaterialOrigin, MaterialRef, MaterialView } from './types';

/** 两类锚点都固定本地保存版；整版本锚点不构造图像区域。 */
export type MaterialCommentAnchor =
  | { kind: 'excerpt'; reference: MaterialEvidenceRef }
  | { kind: 'material_version'; material: MaterialRef };
export type MaterialCommentCreate = { anchor: MaterialCommentAnchor; text: string };
export type MaterialCommentReply = { thread_id: string; expected_version: string; text: string; suggest_resolve: boolean };
export type MaterialCommentSetStatus = { thread_id: string; expected_version: string; status: 'open' | 'resolved'; note: string };
export type MaterialCommentActor = MaterialAuthor & { source_turn_id: string | null; origin: MaterialOrigin | null; at_ms: string };
export type MaterialCommentSource = {
  project_id: string; conversation_id: string; material: MaterialRef; title: string;
  author: MaterialAuthor; origin: MaterialOrigin | null; shared_source: MaterialView['shared_source'];
  producer_instance_id: string | null; producer_coordinator_id: string | null; content_digest: string | null;
};
export type MaterialCommentRoute = {
  message_id: string; recipient: string | null; target_run: string | null;
  destination: 'producer' | 'coordinator' | 'user';
  reason: 'live_producer' | 'coordinator_copy' | 'historical_producer' | 'material_without_run' | 'executor_reply' | 'thread_status';
};
export type MaterialCommentEvent = {
  event_id: string; action: 'comment' | 'reply' | 'suggest_resolve' | 'resolve' | 'reopen';
  text: string; actor: MaterialCommentActor; routes: MaterialCommentRoute[];
};
export type MaterialCommentThread = {
  thread_id: string; version: string; status: 'open' | 'resolved'; anchor: MaterialCommentAnchor;
  excerpt: string | null; location_label: string; source: MaterialCommentSource; events: MaterialCommentEvent[];
};
export type MaterialCommentDelivery = MaterialCommentRoute & {
  delivery: Message['delivery']; turn_id: string | null;
  delivery_view: { effective_pending: boolean; retirement: MessageRetirement | null; current_turn?: CurrentInputView | null };
};
export type MaterialCommentThreadView = { thread: MaterialCommentThread; latest_material_version: string; can_reply: boolean; can_resolve: boolean; deliveries: MaterialCommentDelivery[] };
export type MaterialCommentPage = { material: MaterialRef; latest_material_version: string; items: MaterialCommentThreadView[]; total: number; open: number; next_after: string | null; max_text_bytes: number };
export type MaterialCommentPendingPage = { items: MaterialCommentThreadView[]; total: number; next_after: string | null; max_text_bytes: number };

export function materialCommentAnchorKey(anchor: MaterialCommentAnchor) {
  return anchor.kind === 'excerpt' ? evidenceKey(anchor.reference) : JSON.stringify(['material_version', anchor.material.material_id, anchor.material.version]);
}
export function materialCommentAnchorMaterial(anchor: MaterialCommentAnchor): MaterialRef {
  return anchor.kind === 'excerpt' ? anchor.reference.material : anchor.material;
}
