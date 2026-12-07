import { describe, expect, it } from 'vitest';
import {
  buildConversationLineage,
  buildForkDraftQuote,
  formatForkSourceLabel,
  sanitizeForkSourceMessageId,
} from './lineage';
import type { ConversationSummary } from './types';

function conv(
  id: string,
  name: string,
  extra: Partial<ConversationSummary> = {},
): ConversationSummary {
  return {
    project_id: 'proj-1',
    conversation_id: id,
    name,
    workspace: '/tmp/ws',
    open: true,
    status: 'idle',
    ...extra,
  };
}

describe('conversation lineage helpers', () => {
  it('builds root -> parent -> current ancestors and direct child forks', () => {
    const items = [
      conv('default', '主对话', { status: 'idle' }),
      conv('c1', '主对话 · 分支', {
        parent_conversation_id: 'default',
        fork_source_message_id: 'msg-1',
        fork_source_label: '方案一比较',
        status: 'running',
      }),
      conv('c2', '主对话 · 分支 · 分支', {
        parent_conversation_id: 'c1',
        fork_source_label: '实验参数细化',
        status: 'needs_attention',
      }),
      conv('c1-b', '主对话 · 分支 2', {
        parent_conversation_id: 'default',
        archived: true,
        status: 'closed',
      }),
    ];

    const onLeaf = buildConversationLineage('c2', '主对话 · 分支 · 分支', items);
    expect(onLeaf.ancestors.map(node => node.conversationId)).toEqual(['default', 'c1']);
    expect(onLeaf.ancestors[1].status).toBe('running');
    expect(onLeaf.current.forkSourceLabel).toBe('实验参数细化');
    expect(onLeaf.current.status).toBe('needs_user');
    expect(onLeaf.childrenForks).toEqual([]);

    const onRoot = buildConversationLineage('default', '主对话', items);
    expect(onRoot.ancestors).toEqual([]);
    expect(onRoot.childrenForks.map(node => [node.conversationId, node.status])).toEqual([
      ['c1', 'running'],
      ['c1-b', 'settled'],
    ]);
  });

  it('guards against cyclic lineage metadata and missing deleted parents', () => {
    const cyclic = [
      conv('a', '对话 A', { parent_conversation_id: 'b' }),
      conv('b', '对话 B', { parent_conversation_id: 'a' }),
    ];
    const result = buildConversationLineage('a', '对话 A', cyclic);
    expect(result.ancestors.map(node => node.conversationId)).toEqual(['b']);

    const orphaned = [
      conv('child', '独立分支', {
        parent_conversation_id: 'deleted-parent',
        fork_source_label: '已删除父对话的某条消息',
      }),
    ];
    const orphanResult = buildConversationLineage('child', '独立分支', orphaned);
    expect(orphanResult.ancestors).toEqual([]);
    expect(orphanResult.childrenForks).toEqual([]);
  });

  it('sanitizes source_message_id and source_label to match backend validation rules (including C1 controls)', () => {
    expect(sanitizeForkSourceMessageId(' msg-42\n\t\u0085\u009f ')).toBe('msg-42');
    expect(sanitizeForkSourceMessageId('   ')).toBeUndefined();
    expect(sanitizeForkSourceMessageId('x'.repeat(129))).toBeUndefined();

    expect(formatForkSourceLabel('  第一行\n\t\u0080第二行\u009f   内容  ')).toBe('第一行 第二行 内容');
    const long = formatForkSourceLabel('测试内容'.repeat(20), 20);
    expect(long).toBeDefined();
    expect(Array.from(long!).length).toBeLessThanOrEqual(20);
    expect(long!.endsWith('…')).toBe(true);
    expect(/[\u0000-\u001f\u007f-\u009f]/.test(long!)).toBe(false);
  });

  it('builds a clean concise draft quote without leaking empty input', () => {
    expect(buildForkDraftQuote('主对话', '   ')).toBeNull();
    const quoted = buildForkDraftQuote('实验 A', '行一\n行二');
    expect(quoted).toBe('> 分叉自「实验 A」：\n> 行一\n> 行二\n\n');
  });
});
