import type { OAuthPreview, OAuthStart, OAuthStatus, RemoteSkillImport, RemoteSkillPreview, RemoteSkillRequest, ResourceReceipt, ResourceView, SkillBundle, SkillReview } from './types';

type Send = <T>(path: string, body: unknown, method: 'GET' | 'POST', timeoutMs?: number) => Promise<T>;

/** The parent ApiClient owns the token and transport; this interface only
 * supplies explicit resource methods/paths and reuses its fixed errors/timeouts. */
export class ResourceApi {
  constructor(private readonly send: Send) {}
  previewRemoteSkill(body: RemoteSkillRequest) { return this.send<RemoteSkillPreview>('/remote-skills/preview', body, 'POST', 100_000); }
  importRemoteSkill(body: RemoteSkillImport) { return this.send<ResourceReceipt>('/remote-skills/import', body, 'POST'); }
  reviewSkill(bundle: SkillBundle) { return this.send<SkillReview>('/skills/review', { bundle }, 'POST'); }
  savedSkillFile(id: string, version: string, file: string) { return this.send<{ resource_id: string; version: string; file: string; text: string }>(`/${encodeURIComponent(id)}/skill/file?${new URLSearchParams({ version, file })}`, undefined, 'GET'); }
  enableImportedSkill(id: string, version: string) { return this.send<ResourceView>(`/${encodeURIComponent(id)}/skill/enable`, { expected_version: version, confirmed: true }, 'POST'); }
  oauthStatus(id: string) { return this.send<OAuthStatus>(`/${encodeURIComponent(id)}/oauth`, undefined, 'GET'); }
  previewOAuth(id: string, authorizationServer?: string) { return this.send<OAuthPreview>(`/${encodeURIComponent(id)}/oauth/preview`, { authorization_server: authorizationServer ?? null }, 'POST', 100_000); }
  startOAuth(id: string, body: OAuthStart) { return this.send<OAuthStatus>(`/${encodeURIComponent(id)}/oauth/start`, body, 'POST', 45_000); }
  logoutOAuth(id: string, generation: string) { return this.send<OAuthStatus>(`/${encodeURIComponent(id)}/oauth/logout`, { generation, confirmed: true }, 'POST'); }
}
