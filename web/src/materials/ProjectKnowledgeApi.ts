import type { ProjectConventionAdopt, ProjectConventionAdoption, ProjectConventionClear, ProjectConventions } from './types';

type Send = <T>(path: string, body: unknown, method: 'GET' | 'POST') => Promise<T>;

/** Reuses the ApiClient's authentication, conversation scope and transport. */
export class ProjectKnowledgeApi {
  constructor(private readonly send: Send) {}
  conventions() { return this.send<ProjectConventions>('', undefined, 'GET'); }
  adopt(body: ProjectConventionAdopt) { return this.send<{ adoption: ProjectConventionAdoption; conventions: ProjectConventions }>('/adoptions', body, 'POST'); }
  clear(body: ProjectConventionClear) { return this.send<{ cleared: true; conventions: ProjectConventions }>('/clear', body, 'POST'); }
}
