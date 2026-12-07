import { describe, expect, it } from 'vitest';
import {
  HANDOFF_SNIPPET_LIMIT,
  buildNewConversationHandoffPayload,
  isSendAndNewConversationShortcut,
  type SendAndNewConversationEvent,
} from './sendAndNewConversation';

function key(overrides: Partial<SendAndNewConversationEvent> = {}): SendAndNewConversationEvent {
  return { key: 'Enter', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...overrides };
}

describe('Mod+Alt+Enter', () => {
  it('accepts Ctrl+Alt+Enter and Meta+Alt+Enter', () => {
    expect(isSendAndNewConversationShortcut(key({ ctrlKey: true, altKey: true }))).toBe(true);
    expect(isSendAndNewConversationShortcut(key({ metaKey: true, altKey: true }))).toBe(true);
  });

  it('rejects plain Enter, modified Enter without the full chord, and Shift variants', () => {
    expect(isSendAndNewConversationShortcut(key())).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ ctrlKey: true }))).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ altKey: true }))).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ metaKey: true }))).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ ctrlKey: true, altKey: true, shiftKey: true }))).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ metaKey: true, altKey: true, shiftKey: true }))).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ key: 'a', ctrlKey: true, altKey: true }))).toBe(false);
  });

  it('rejects IME composition reported either way', () => {
    expect(isSendAndNewConversationShortcut(key({ ctrlKey: true, altKey: true, isComposing: true }))).toBe(false);
    expect(isSendAndNewConversationShortcut(key({ ctrlKey: true, altKey: true, keyCode: 229 }))).toBe(false);
  });
});

describe('new conversation handoff', () => {
  const source = {
    draftText: '  把第 4 页的消融实验结论补进方法部分。  ',
    sourceConversationId: '0b6f1a52-6a1f-4f0f-9f6e-5d0f0f1f2a3b',
    sourceConversationTitle: '消融实验复盘',
  };

  it('carries the trimmed draft and a visible title-anchored source reference', () => {
    const payload = buildNewConversationHandoffPayload({ ...source, sourceMessageSnippet: 'Figure 2 shows\n the ablation.' });
    expect(payload).not.toBeNull();
    expect(payload?.text).toBe('把第 4 页的消融实验结论补进方法部分。');
    expect(payload?.sourceReference).toBe('来源对话：消融实验复盘 · 「Figure 2 shows the ablation.」');
    expect(payload?.prompt).toBe(`来源对话：消融实验复盘 · 「Figure 2 shows the ablation.」\n\n把第 4 页的消融实验结论补进方法部分。`);
    expect(payload?.source.conversationId).toBe(source.sourceConversationId);
  });

  it('keeps native sessions out: only Lab conversation identity is structured, never visible', () => {
    const payload = buildNewConversationHandoffPayload(source);
    expect(payload).not.toBeNull();
    expect(Object.keys(payload ?? {}).some(name => /session/iu.test(name))).toBe(false);
    expect(payload?.prompt).not.toContain(source.sourceConversationId);
    expect(payload?.sourceReference).toBe('来源对话：消融实验复盘');
    expect(payload?.source.messageSnippet).toBeNull();
  });

  it('bounds the quoted snippet and collapses its whitespace', () => {
    const payload = buildNewConversationHandoffPayload({ ...source, sourceMessageSnippet: `${'长'.repeat(300)}\n\n尾部` });
    expect(payload).not.toBeNull();
    const snippet = payload?.source.messageSnippet ?? '';
    expect(snippet.length).toBeLessThanOrEqual(HANDOFF_SNIPPET_LIMIT);
    expect(snippet.endsWith('…')).toBe(true);
    expect(snippet).not.toContain('\n');
    expect(payload?.sourceReference.startsWith('来源对话：消融实验复盘 · 「')).toBe(true);
  });

  it('returns null for empty drafts and keeps an unnamed source honest', () => {
    expect(buildNewConversationHandoffPayload({ ...source, draftText: '   \n ' })).toBeNull();
    expect(buildNewConversationHandoffPayload({ ...source, sourceConversationTitle: '  ' })?.sourceReference)
      .toBe('来源对话：未命名对话');
  });
});
