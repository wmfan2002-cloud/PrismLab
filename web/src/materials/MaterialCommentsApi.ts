import type { MaterialCommentCreate, MaterialCommentPage, MaterialCommentPendingPage, MaterialCommentReply, MaterialCommentSetStatus, MaterialCommentThreadView } from './MaterialCommentsTypes';
import type { MaterialRef } from './types';

type Send = <T>(path: string, body: unknown, method: 'GET' | 'POST') => Promise<T>;

/** 沿 ApiClient 使用准确本地对话的认证与传输。 */
export class MaterialCommentsApi {
  constructor(private readonly send: Send) {}
  list(material: MaterialRef, after?: string) {
    const params = new URLSearchParams({ material_id: material.material_id, version: material.version, limit: '20' });
    if (after) params.set('after', after);
    return this.send<MaterialCommentPage>(`/material-comments?${params}`, undefined, 'GET');
  }
  pending(after?: string, limit = 20) {
    const params = new URLSearchParams({ limit: String(limit) });
    if (after) params.set('after', after);
    return this.send<MaterialCommentPendingPage>(`/material-comments/open?${params}`, undefined, 'GET');
  }
  read(threadId: string) { return this.send<MaterialCommentThreadView>(`/material-comments/${encodeURIComponent(threadId)}`, undefined, 'GET'); }
  create(body: MaterialCommentCreate & { command_id: string }) { return this.send<MaterialCommentThreadView>('/material-comments', body, 'POST'); }
  reply(body: MaterialCommentReply & { command_id: string }) { return this.send<MaterialCommentThreadView>('/material-comment-replies', body, 'POST'); }
  setStatus(body: MaterialCommentSetStatus & { command_id: string }) { return this.send<MaterialCommentThreadView>('/material-comment-status', body, 'POST'); }
}
