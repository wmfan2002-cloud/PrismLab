import { describe, expect, it } from 'vitest';
import type { ResourceSelection } from '../resources/types';
import { insertResourceDraft } from './resourceDraft';

const proposal: ResourceSelection = { kind: 'mcp', id: 'papers', title: '论文检索', reference: { source: 'library', kind: 'mcp', name: '论文检索', resource_id: 'papers', version: '7' } };
const prompt: ResourceSelection = { kind: 'prompt', id: 'review', title: '证据复核', text: '  核对引用。\n保留限定条件。\n' };

describe('selected resources in an authored draft', () => {
  it('keeps authored content byte-for-byte through repeated tool proposals', () => {
    const draft = '希望使用我指定的方法。\n  保留原来的空格。\n';
    expect(insertResourceDraft(insertResourceDraft(draft, proposal), proposal)).toBe(draft);
    expect(insertResourceDraft('', proposal)).toBe('');
  });
  it('consumes only the current slash fragment while preserving surrounding text', () => {
    expect(insertResourceDraft('前文 / 后文', proposal, { start: 3, end: 4 })).toBe('前文  后文');
    expect(insertResourceDraft('/检索', proposal, { start: 0, end: 3 })).toBe('');
    expect(insertResourceDraft('原草稿', proposal, { start: 0, end: 1 })).toBe('原草稿');
    expect(insertResourceDraft('前文 /', proposal, { start: 3, end: 12 })).toBe('前文 /');
  });
  it('continues inserting exact prompt bodies for both entry points', () => {
    expect(insertResourceDraft('原草稿', prompt)).toBe(`原草稿\n${prompt.text}`);
    expect(insertResourceDraft('原草稿\n', prompt)).toBe(`原草稿\n${prompt.text}`);
    expect(insertResourceDraft('前文 / 后文', prompt, { start: 3, end: 4 })).toBe(`前文 ${prompt.text} 后文`);
  });
});
