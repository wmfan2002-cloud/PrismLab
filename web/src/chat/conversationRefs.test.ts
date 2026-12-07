import { createElement, useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { EvidenceContext } from '../evidence/context';
import type { MaterialEvidenceRef } from '../evidence/types';
import { instances } from '../test/chatFixtures';
import ChatComposer from './ChatComposer';
import ConversationRefChip from './ConversationRefChip';
import MessageView from './MessageView';
import RichMarkdown from './RichMarkdown';
import { TranscriptProvider } from './transcript/context';
import type { Message, ResolvedConversationRef } from './types';
import {
  CONVERSATION_ID_PATTERN,
  PRISMLAB_CONVERSATION_REF_MIME,
  extractConversationIds,
  formatReferencedConversationsBlock,
  formatShortConversationId,
  parseConversationClipboardRef,
  removeConversationIdFromText,
  serializeConversationClipboardRef,
  splitTextWithConversationIds,
  stripReferencedConversationsBlock,
  type ConversationRefCandidate,
} from './conversationRefs';

const SHORT_ID_A = 'pl-c-7k9m2x4q8n3p';
const SHORT_ID_B = 'pl-c-1a2b3c4d5e6f';
const LEGACY_ID = 'conversation-0123456789abcdef0123456789abcdef';

function sampleMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-conv-ref-1',
    sequence: '1',
    author: 'user',
    instance_id: null,
    task_id: null,
    run_id: null,
    kind: 'text',
    text: '',
    delivery: 'processed',
    delivery_applicable: false,
    recipient: null,
    turn_id: null,
    ...overrides,
  };
}

describe('conversationRefs pure utilities', () => {
  it('extracts short pl-c and legacy conversation IDs including Chinese punctuation adjacency and URIs while rejecting invalid tokens/URLs', () => {
    const text = [
      `参考${SHORT_ID_A.toUpperCase()}的内容，以及（${LEGACY_ID.toUpperCase()}）的结论。`,
      `也可以直接打开 prismlab://conversation/${SHORT_ID_B} 或重复 ${SHORT_ID_A}。`,
      'See pl-c-9z8y7x6w5v4u.',
      '忽略非法长度 pl-c-7k9m2x4q8n3 和 pl-c-7k9m2x4q8n3p1 以及 foo-pl-c-7k9m2x4q8n3p 与 pl-c-7k9m2x4q8n3p-bar。',
      '忽略非十六进制 conversation-0123456789abcdef0123456789abcdeg 和短的 conversation-0123456789abcdef0123456789abcde。',
      '忽略外部链接 https://example.com/pl-c-aaaaaaaaaaaa 与 https://example.com/?id=pl-c-bbbbbbbbbbbb 与路径 dir/pl-c-cccccccccccc.json。',
    ].join('\n');

    expect(extractConversationIds(text)).toEqual([
      SHORT_ID_A,
      LEGACY_ID,
      SHORT_ID_B,
      'pl-c-9z8y7x6w5v4u',
    ]);
    expect(CONVERSATION_ID_PATTERN.flags).toContain('i');
  });

  it('skips fenced code blocks only when skipCodeBlocks is requested', () => {
    const markdown = [
      `正文引用 ${SHORT_ID_A}`,
      '```bash',
      `echo ${SHORT_ID_B}`,
      '```',
      '~~~text',
      LEGACY_ID,
      '~~~',
    ].join('\n');

    expect(extractConversationIds(markdown)).toEqual([SHORT_ID_A, SHORT_ID_B, LEGACY_ID]);
    expect(extractConversationIds(markdown, { skipCodeBlocks: true })).toEqual([SHORT_ID_A]);
  });

  it('splits plain text cleanly into alternating text and conversation ID segments preserving verbatim characters', () => {
    const input = `第一行：参考${SHORT_ID_A}的内容\n第二行见 prismlab://conversation/${SHORT_ID_B}！`;
    const segments = splitTextWithConversationIds(input);

    expect(segments).toEqual([
      { kind: 'text', value: '第一行：参考' },
      { kind: 'conversation_id', id: SHORT_ID_A, raw: SHORT_ID_A },
      { kind: 'text', value: '的内容\n第二行见 ' },
      { kind: 'conversation_id', id: SHORT_ID_B, raw: `prismlab://conversation/${SHORT_ID_B}` },
      { kind: 'text', value: '！' },
    ]);
    const reconstructed = segments
      .map(segment => (segment.kind === 'text' ? segment.value : segment.raw))
      .join('');
    expect(reconstructed).toBe(input);
  });

  it('removes a referenced conversation ID from draft text cleanly without leaving stray double spaces', () => {
    expect(removeConversationIdFromText(`请对比 ${SHORT_ID_A} 和 ${SHORT_ID_B}`, SHORT_ID_A))
      .toBe(`请对比 和 ${SHORT_ID_B}`);
    expect(removeConversationIdFromText(`打开 prismlab://conversation/${SHORT_ID_A}`, SHORT_ID_A))
      .toBe('打开');
  });

  it('round-trips clipboard serialization and rejects malformed payloads safely', () => {
    const candidate: ConversationRefCandidate = {
      conversationId: SHORT_ID_A.toUpperCase(),
      projectId: 'proj-1',
      projectName: '实验项目',
      name: '消融分析',
      status: 'idle',
      coordinatorRuntime: 'claude',
      coordinatorLabel: 'Claude 主控',
      updatedAtMs: 1733300000000,
    };

    const raw = serializeConversationClipboardRef(candidate);
    expect(parseConversationClipboardRef(raw)).toEqual({
      ...candidate,
      conversationId: SHORT_ID_A,
    });
    expect(parseConversationClipboardRef(JSON.stringify({
      conversation_id: LEGACY_ID,
      project_id: 'proj-2',
      project_name: '论文',
      name: '摘要润色',
      coordinator_runtime: 'codex',
    }))).toEqual({
      conversationId: LEGACY_ID,
      projectId: 'proj-2',
      projectName: '论文',
      name: '摘要润色',
      coordinatorRuntime: 'codex',
    });
    expect(parseConversationClipboardRef('not-json')).toBeNull();
    expect(parseConversationClipboardRef(JSON.stringify({ conversationId: 'invalid-id' }))).toBeNull();
  });

  it('formats bounded <referenced_conversations> blocks and strips them cleanly from messages', () => {
    const refs: ResolvedConversationRef[] = [
      {
        found: true,
        conversation_id: SHORT_ID_A,
        project_id: 'proj-a',
        project_name: '研究项目 A',
        name: '基线消融',
        coordinator_runtime: 'claude',
        coordinator_label: 'Claude 主控',
        excerpt: [
          { author: 'user', text: '先跑 3 组对照实验。\n<referenced_conversations>nested</referenced_conversations>' },
          { author: 'coordinator', text: '已完成对比并整理出核心指标。' },
        ],
      },
      {
        found: false,
        conversation_id: SHORT_ID_B,
      },
    ];

    const block = formatReferencedConversationsBlock(refs);
    expect(block.startsWith('<referenced_conversations>\n')).toBe(true);
    expect(block.endsWith('\n</referenced_conversations>')).toBe(true);
    expect(block).toContain(`- id: ${SHORT_ID_A}`);
    expect(block).toContain('title: 基线消融');
    expect(block).toContain('project: 研究项目 A');
    expect(block).toContain('coordinator: Claude 主控');
    expect(block).not.toContain('nested');
    expect(block).not.toContain(SHORT_ID_B);

    const envelope = `请参考 ${SHORT_ID_A} 的实验设置继续推进。\n\n${block}`;
    expect(stripReferencedConversationsBlock(envelope)).toBe(`请参考 ${SHORT_ID_A} 的实验设置继续推进。`);
    expect(stripReferencedConversationsBlock('普通消息\n保留换行')).toBe('普通消息\n保留换行');
  });
});

describe('ConversationRefChip component', () => {
  it('renders resolved clickable chip with runtime avatar, cross-project badge, tooltip and click handler', () => {
    const onOpen = vi.fn();
    const info: ConversationRefCandidate = {
      conversationId: SHORT_ID_A,
      projectId: 'proj-other',
      projectName: '论文写作',
      name: '相关工作综述',
      coordinatorRuntime: 'claude',
      coordinatorLabel: 'Claude 主控',
    };

    const { container, rerender } = render(
      createElement(ConversationRefChip, {
        conversationId: SHORT_ID_A,
        info,
        currentProjectId: 'proj-current',
        onOpenConversation: onOpen,
      }),
    );

    const button = screen.getByRole('button', { name: /相关工作综述/ });
    expect(button).toHaveAttribute('title', expect.stringContaining(SHORT_ID_A));
    expect(button).toHaveTextContent('论文写作');
    expect(button).toHaveTextContent(formatShortConversationId(SHORT_ID_A));
    expect(container.querySelector('.conversation-ref-avatar')).toHaveAttribute('data-runtime', 'claude');
    expect(container.querySelector('[style]')).toBeNull();

    fireEvent.click(button);
    expect(onOpen).toHaveBeenCalledWith('proj-other', SHORT_ID_A);

    // Same project hides the redundant cross-project badge.
    rerender(
      createElement(ConversationRefChip, {
        conversationId: SHORT_ID_A,
        info,
        currentProjectId: 'proj-other',
        onOpenConversation: onOpen,
      }),
    );
    expect(screen.queryByText('论文写作')).not.toBeInTheDocument();
  });

  it('renders loading and missing fallbacks as non-interactive spans with descriptive tooltips', () => {
    const { rerender, container } = render(
      createElement(ConversationRefChip, {
        conversationId: SHORT_ID_A,
        state: 'loading',
      }),
    );

    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    expect(screen.getByText('正在识别对话…')).toBeVisible();
    expect(container.querySelector('[data-state="loading"]')).toHaveAttribute('title', expect.stringContaining(SHORT_ID_A));

    rerender(
      createElement(ConversationRefChip, {
        conversationId: SHORT_ID_A,
        state: 'missing',
      }),
    );
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
    const missingChip = container.querySelector('[data-state="missing"]');
    expect(missingChip).toHaveTextContent(SHORT_ID_A);
    expect(missingChip).toHaveAttribute('title', expect.stringContaining('未找到对应对话'));
  });

  it('deduplicates concurrent lazy TranscriptProvider resolutions for repeated IDs', async () => {
    const resolveConversationRef = vi.fn(async (id: string): Promise<ResolvedConversationRef | null> => ({
      found: true,
      conversation_id: id,
      project_id: 'proj-lazy',
      project_name: '延迟项目',
      name: '共享解析结果',
      coordinator_runtime: 'claude',
    }));
    const onOpenConversationRef = vi.fn();

    render(
      createElement(
        TranscriptProvider,
        {
          instances,
          currentProjectId: 'proj-cur',
          resolveConversationRef,
          onOpenConversationRef,
          children: createElement(
            'div',
            null,
            createElement(ConversationRefChip, { conversationId: SHORT_ID_A, inline: true }),
            createElement(ConversationRefChip, { conversationId: SHORT_ID_A, inline: true }),
          ),
        },
      ),
    );

    await waitFor(() => {
      expect(screen.getAllByRole('button', { name: /^共享解析结果/ })).toHaveLength(2);
    });
    expect(resolveConversationRef).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getAllByRole('button', { name: /^共享解析结果/ })[0]);
    expect(onOpenConversationRef).toHaveBeenCalledWith('proj-lazy', SHORT_ID_A);
  });
});

describe('MessageView & RichMarkdown cross-conversation rendering', () => {
  it('strips <referenced_conversations> from user messages and renders clickable inline conversation chips', () => {
    const onOpenConversationRef = vi.fn();
    const candidate: ConversationRefCandidate = {
      conversationId: SHORT_ID_A,
      projectId: 'proj-b',
      projectName: '模型评估',
      name: '基线对比',
      coordinatorRuntime: 'codex',
    };
    const hiddenBlock = formatReferencedConversationsBlock([
      { found: true, conversation_id: SHORT_ID_A, name: '基线对比', project_name: '模型评估' },
    ]);

    const { container } = render(
      createElement(
        TranscriptProvider,
        {
          instances,
          currentProjectId: 'proj-a',
          conversationLookup: (id: string) => (id === SHORT_ID_A ? candidate : null),
          onOpenConversationRef,
          children: createElement(MessageView, {
            message: sampleMessage({
              text: `请结合${SHORT_ID_A}的结果\n继续做误差分析。\n\n${hiddenBlock}`,
            }),
            instances,
          }),
        },
      ),
    );

    expect(container.textContent).not.toContain('<referenced_conversations>');
    expect(container.textContent).not.toContain('title: 基线对比');
    const chip = screen.getByRole('button', { name: /基线对比/ });
    expect(chip).toHaveTextContent('模型评估');
    fireEvent.click(chip);
    expect(onOpenConversationRef).toHaveBeenCalledWith('proj-b', SHORT_ID_A);
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders a meta pill row of conversation chips alongside inline [cite:1] citations', () => {
    const onOpenConversationRef = vi.fn();
    const ref: MaterialEvidenceRef = {
      owner: { project_id: 'p', conversation_id: 'one' },
      material: { material_id: 'paper-1', version: '1' },
      content_digest: 'a'.repeat(64),
      integrity_origin: 'captured_file',
      location: {
        kind: 'pdf_page_text',
        page: 2,
        extractor_id: 'pdf-extract@0.12.1+lopdf@0.42.0',
        configuration_id: 'prismlab-pdf-v1-strict',
        text_digest: 'b'.repeat(64),
        start_byte: '0',
        end_byte: '0',
      },
    };

    render(
      createElement(
        EvidenceContext.Provider,
        {
          value: {
            owner: { project_id: 'p', conversation_id: 'one' },
            locked: false,
            add: vi.fn(() => true),
            open: vi.fn(),
            materialMeta: { 'paper-1': { title: '消融论文', latestVersion: '1' } },
          },
        },
        createElement(
          TranscriptProvider,
          {
            instances,
            currentProjectId: 'p',
            conversationLookup: (id: string) => (id === SHORT_ID_A ? {
              conversationId: SHORT_ID_A,
              projectId: 'p',
              projectName: '主项目',
              name: '历史实验',
              coordinatorRuntime: 'claude',
            } : null),
            onOpenConversationRef,
            children: createElement(MessageView, {
              message: sampleMessage({
                text: `核对论文 [cite:1] 并参照 ${SHORT_ID_A} 的设置。`,
                evidence_refs: [ref],
              }),
              instances,
            }),
          },
        ),
      ),
    );

    const row = screen.getByLabelText('引用的站内对话');
    const chip = within(row).getByRole('button', { name: /历史实验/ });
    fireEvent.click(chip);
    expect(onOpenConversationRef).toHaveBeenCalledWith('p', SHORT_ID_A);
  });

  it('upgrades bare IDs, single-ID inline code, and prismlab://conversation links in RichMarkdown without touching code blocks', () => {
    const onOpenConversationRef = vi.fn();
    const lookup = (id: string): ConversationRefCandidate | null => {
      if (id === SHORT_ID_A) {
        return { conversationId: SHORT_ID_A, projectId: 'p1', projectName: '项目一', name: '方案一', coordinatorRuntime: 'claude' };
      }
      if (id === SHORT_ID_B) {
        return { conversationId: SHORT_ID_B, projectId: 'p2', projectName: '项目二', name: '方案二', coordinatorRuntime: 'codex' };
      }
      return null;
    };

    const md = [
      `可参考 ${SHORT_ID_A}、\`${SHORT_ID_B}\` 以及 [旧对话](prismlab://conversation/${SHORT_ID_A})。`,
      '',
      '```bash',
      `# code block stays untouched: ${SHORT_ID_A}`,
      '```',
      '',
      `外链保持原样：https://example.com/${SHORT_ID_A}`,
    ].join('\n');

    const { container } = render(
      createElement(
        TranscriptProvider,
        {
          instances,
          currentProjectId: 'p1',
          conversationLookup: lookup,
          onOpenConversationRef,
          children: createElement(RichMarkdown, { text: md }),
        },
      ),
    );

    const chips = container.querySelectorAll('button.conversation-ref-chip');
    expect(chips).toHaveLength(3);
    fireEvent.click(chips[1]);
    expect(onOpenConversationRef).toHaveBeenCalledWith('p2', SHORT_ID_B);

    const pre = container.querySelector('pre');
    expect(pre?.textContent).toContain(`# code block stays untouched: ${SHORT_ID_A}`);
    expect(pre?.querySelector('.conversation-ref-chip')).toBeNull();
    expect(screen.getByRole('link', { name: `https://example.com/${SHORT_ID_A}` })).toHaveAttribute(
      'href',
      `https://example.com/${SHORT_ID_A}`,
    );
  });
});

describe('ChatComposer conversation reference detection, paste seeding and @ mention picker', () => {
  it('detects typed IDs, resolves once via async cache, seeds instantly on MIME paste, and supports removal', async () => {
    const onOpenConversationRef = vi.fn();
    const onResolveConversationRef = vi.fn(async (id: string): Promise<ResolvedConversationRef | null> => ({
      found: true,
      conversation_id: id,
      project_id: 'proj-remote',
      project_name: '远端项目',
      name: '异步解析对话',
      coordinator_runtime: 'gemini',
    }));

    function Harness() {
      const [value, setValue] = useState(`请参考 ${SHORT_ID_A}`);
      return createElement(ChatComposer, {
        value,
        onChange: setValue,
        onSend: vi.fn(),
        onStop: vi.fn(),
        canSend: true,
        canStop: false,
        currentProjectId: 'proj-local',
        onResolveConversationRef,
        onOpenConversationRef,
      });
    }

    render(createElement(Harness));

    expect(screen.getByText('已识别站内对话')).toBeVisible();
    await waitFor(() => {
      expect(screen.getByRole('button', { name: /^异步解析对话/ })).toBeVisible();
    });
    expect(onResolveConversationRef).toHaveBeenCalledTimes(1);
    expect(onResolveConversationRef).toHaveBeenCalledWith(SHORT_ID_A);

    fireEvent.click(screen.getByRole('button', { name: /^异步解析对话/ }));
    expect(onOpenConversationRef).toHaveBeenCalledWith('proj-remote', SHORT_ID_A);

    // Paste custom MIME payload -> seeds local cache immediately without calling async resolver.
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
    const clipboardJson = serializeConversationClipboardRef({
      conversationId: SHORT_ID_B,
      projectId: 'proj-pasted',
      projectName: '剪贴板项目',
      name: '零延迟识别对话',
      coordinatorRuntime: 'claude',
    });
    const pasteEvent = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(pasteEvent, 'clipboardData', {
      value: {
        files: [],
        types: [PRISMLAB_CONVERSATION_REF_MIME],
        getData: (type: string) => (type === PRISMLAB_CONVERSATION_REF_MIME ? clipboardJson : ''),
      },
    });
    input.dispatchEvent(pasteEvent);

    await waitFor(() => {
      expect(screen.getByRole('button', { name: /^零延迟识别对话/ })).toBeVisible();
    });
    expect(onResolveConversationRef).toHaveBeenCalledTimes(1);

    // Remove the first chip -> strips ID from draft.
    fireEvent.click(screen.getByRole('button', { name: '移除对话引用 异步解析对话' }));
    expect(input).toHaveValue(`请参考 ${SHORT_ID_B}`);
  });

  it('auto-switches MentionMenu to 对话 tab when typing @pl-c- alongside members and files tabs', () => {
    const availableConversations: ConversationRefCandidate[] = [
      {
        conversationId: SHORT_ID_B,
        projectId: 'proj-2',
        projectName: '实验项目',
        name: '参数调优记录',
        coordinatorRuntime: 'codex',
        updatedAtMs: 100,
      },
    ];

    function MultiTabHarness() {
      const [value, setValue] = useState('');
      return createElement(ChatComposer, {
        value,
        onChange: setValue,
        onSend: vi.fn(),
        onStop: vi.fn(),
        canSend: true,
        canStop: false,
        currentProjectId: 'proj-1',
        mentions: {
          members: [{ instance_id: 'claude-one', label: '审查实例', runtime: 'claude', available: true, active_runs: 0, coordinates: false }],
          status: 'ready',
          onOpen: vi.fn(),
          onPick: vi.fn(() => true),
        },
        fileMentions: {
          items: [{ path: 'src/main.ts' }],
          status: 'ready',
          onOpen: vi.fn(),
          onPick: vi.fn(() => true),
        },
        availableConversations,
      });
    }

    render(createElement(MultiTabHarness));
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
    fireEvent.change(input, { target: { value: '@pl-c-1a2b', selectionStart: 10, selectionEnd: 10 } });

    expect(screen.getByRole('tab', { name: '执行者' })).toHaveAttribute('aria-selected', 'false');
    expect(screen.getByRole('tab', { name: '文件' })).toHaveAttribute('aria-selected', 'false');
    expect(screen.getByRole('tab', { name: '对话' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('option', { name: /参数调优记录/ })).toHaveAttribute('aria-selected', 'true');

    fireEvent.keyDown(input, { key: 'Tab' });
    expect(input).toHaveValue(`${SHORT_ID_B} `);
  });

  it('supports picking an internal conversation via @ mention menu and excludes currentConversationId', () => {
    const availableConversations: ConversationRefCandidate[] = [
      {
        conversationId: SHORT_ID_A,
        projectId: 'proj-1',
        projectName: '主项目',
        name: '当前对话',
        coordinatorRuntime: 'claude',
        updatedAtMs: 200,
      },
      {
        conversationId: SHORT_ID_B,
        projectId: 'proj-2',
        projectName: '实验项目',
        name: '消融实验记录',
        coordinatorRuntime: 'codex',
        updatedAtMs: 100,
      },
    ];

    function MentionHarness() {
      const [value, setValue] = useState('');
      return createElement(ChatComposer, {
        value,
        onChange: setValue,
        onSend: vi.fn(),
        onStop: vi.fn(),
        canSend: true,
        canStop: false,
        currentProjectId: 'proj-1',
        currentConversationId: SHORT_ID_A,
        availableConversations,
      });
    }

    render(createElement(MentionHarness));
    const input = screen.getByRole('textbox', { name: '发送给主控的消息' });
    fireEvent.change(input, { target: { value: '@消融', selectionStart: 3, selectionEnd: 3 } });

    expect(screen.queryByRole('option', { name: /当前对话/ })).not.toBeInTheDocument();
    const option = screen.getByRole('option', { name: /消融实验记录/ });
    expect(option).toHaveAttribute('aria-selected', 'true');

    fireEvent.keyDown(input, { key: 'Enter' });
    expect(input).toHaveValue(`${SHORT_ID_B} `);
    expect(screen.getByText('已识别站内对话')).toBeVisible();
  });
});
