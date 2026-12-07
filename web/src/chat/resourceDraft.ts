import type { ResourceSelection } from '../resources/types';

/** Both entry points preserve authored text; only prompts insert a body. A selected slash is consumed. */
export function insertResourceDraft(draft: string, selection: ResourceSelection, range?: { start: number; end: number }) {
  const text = selection.kind === 'prompt' ? selection.text : '';
  if (range && range.start >= 0 && range.end <= draft.length && draft.slice(range.start, range.end).startsWith('/')) {
    return `${draft.slice(0, range.start)}${text}${draft.slice(range.end)}`;
  }
  return selection.kind === 'prompt' ? `${draft}${draft && !draft.endsWith('\n') ? '\n' : ''}${text}` : draft;
}
