import type { MaterialRef } from '../materials/types';

export type ProjectSearchItem = {
  kind: 'conversation' | 'message' | 'task' | 'material' | 'file';
  id: string; title: string; snippet?: string;
  conversation_id?: string; task_id?: string; run_id?: string;
  material?: MaterialRef; path?: string; line?: number | null;
};
export type ProjectSearchResult = { items: ProjectSearchItem[]; truncated: boolean };
export type ProjectSearchNavigation = { id: number; item: ProjectSearchItem };
