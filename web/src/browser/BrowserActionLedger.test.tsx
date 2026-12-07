import { useState } from 'react';
import { fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  BrowserApi,
} from './browserApi';
import {
  BrowserActionLedger,
  formatActionLedgerMarkdown,
} from './BrowserActionLedger';
import {
  BrowserDiagnosticsDrawer,
  formatDiagnosticsForAssistant,
  redactSensitiveUrl,
} from './BrowserDiagnosticsDrawer';
import {
  BrowserReferenceTray,
  DESIGN_QUICK_INTENTS,
  hasDesignIntentInNote,
  toggleDesignIntentInNote,
} from './BrowserReferenceTray';
import {
  MAX_ACTION_LEDGER_ENTRIES,
  upsertActionLedgerEntry,
  useBrowserSession,
} from './useBrowserSession';
import type {
  BrowserActionLedgerEntry,
  BrowserAgentAction,
  BrowserPickedReference,
} from './types';

function makeAction(overrides: Partial<BrowserAgentAction> = {}): BrowserAgentAction {
  return {
    tab_id: 'tab-1',
    actor_label: 'Codex',
    tool: 'lab_browser_click',
    summary: '点击登录按钮',
    rect: { x: 120, y: 240, width: 96, height: 36 },
    phase: 'done',
    timestamp_ms: new Date(2026, 10, 28, 10, 15, 30).getTime(),
    ...overrides,
  };
}

function makeLedgerEntry(
  overrides: Partial<BrowserActionLedgerEntry> = {},
): BrowserActionLedgerEntry {
  const base = makeAction();
  return {
    id: `${overrides.tab_id ?? base.tab_id}\u0000${overrides.timestamp_ms ?? base.timestamp_ms}\u0000${overrides.tool ?? base.tool}\u0000${overrides.summary ?? base.summary}`,
    tab_id: base.tab_id,
    actor_label: base.actor_label,
    tool: base.tool,
    summary: base.summary,
    phase: 'done',
    rect: { x: 120, y: 240, width: 96, height: 36 },
    timestamp_ms: base.timestamp_ms,
    ...overrides,
  };
}

function makePickedRef(
  overrides: Partial<BrowserPickedReference> = {},
): BrowserPickedReference {
  return {
    id: 'ref-1',
    tab_id: 'tab-1',
    page_url: 'http://localhost:5173/dashboard',
    page_title: 'Dashboard',
    picked_at_ms: 1700000000000,
    note: '',
    crop_data_url: null,
    result: {
      selector: 'button.primary-cta',
      tag: 'BUTTON',
      text: '开始实验',
      outer_html_excerpt: '<button class="primary-cta">开始实验</button>',
      rect: { x: 48.4, y: 210.6, width: 120.2, height: 36.4 },
      screenshot_path: 'attachments/pick-1.png',
    },
    ...overrides,
  };
}

function makeSseResponse(chunks: string[]): Response {
  const encoder = new TextEncoder();
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) {
        controller.enqueue(encoder.encode(chunk));
      }
      controller.close();
    },
  });
  return new Response(stream, {
    status: 200,
    headers: { 'Content-Type': 'text/event-stream' },
  });
}

describe('upsertActionLedgerEntry', () => {
  it('deduplicates identical actions and transitions running -> done/error in place', () => {
    const t0 = 1_700_000_000_000;
    let ledger: BrowserActionLedgerEntry[] = [];

    // 1. Start running action with rect tuple
    ledger = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0,
        phase: 'running',
        rect: [10, 20, 100, 40],
      }),
    );
    expect(ledger).toHaveLength(1);
    expect(ledger[0].phase).toBe('running');
    expect(ledger[0].rect).toEqual({ x: 10, y: 20, width: 100, height: 40 });

    // 2. Identical running replay is a no-op (reference-equal)
    const afterDup = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0,
        phase: 'running',
        rect: [10, 20, 100, 40],
      }),
    );
    expect(afterDup).toBe(ledger);
    expect(afterDup).toHaveLength(1);

    // 3. Same key transitions running -> done, preserving previous rect when omitted
    ledger = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0,
        phase: 'done',
        rect: null,
      }),
    );
    expect(ledger).toHaveLength(1);
    expect(ledger[0].phase).toBe('done');
    expect(ledger[0].rect).toEqual({ x: 10, y: 20, width: 100, height: 40 });

    // 4. Stale running snapshot never regresses done back to running
    const afterStale = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0,
        phase: 'running',
      }),
    );
    expect(afterStale).toBe(ledger);
    expect(afterStale[0].phase).toBe('done');

    // 5. Running entry followed by later-timestamp error transitions in place
    ledger = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0 + 500,
        tool: 'lab_browser_type',
        summary: '输入账号',
        phase: 'running',
        rect: { x: 20, y: 60, width: 180, height: 32 },
      }),
    );
    expect(ledger).toHaveLength(2);
    ledger = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0 + 900,
        tool: 'lab_browser_type',
        summary: '输入账号',
        phase: 'error',
        rect: null,
      }),
    );
    expect(ledger).toHaveLength(2);
    expect(ledger[1].phase).toBe('error');
    expect(ledger[1].rect).toEqual({ x: 20, y: 60, width: 180, height: 32 });
    expect(ledger[1].updated_at_ms).toBe(t0 + 900);

    // 6. Replaying the completed status.last_agent_action with updated timestamp does not duplicate
    const afterStatusReplay = upsertActionLedgerEntry(
      ledger,
      makeAction({
        timestamp_ms: t0 + 900,
        tool: 'lab_browser_type',
        summary: '输入账号',
        phase: 'error',
        rect: null,
      }),
    );
    expect(afterStatusReplay).toBe(ledger);
    expect(afterStatusReplay).toHaveLength(2);
  });

  it('enforces the 200-entry chronological ring-buffer cap', () => {
    let ledger: BrowserActionLedgerEntry[] = [];
    for (let i = 0; i < MAX_ACTION_LEDGER_ENTRIES + 25; i += 1) {
      ledger = upsertActionLedgerEntry(
        ledger,
        makeAction({
          timestamp_ms: 1_700_000_000_000 + i * 10,
          summary: `step-${i}`,
          phase: 'done',
        }),
      );
    }
    expect(ledger).toHaveLength(MAX_ACTION_LEDGER_ENTRIES);
    expect(ledger[0].summary).toBe('step-25');
    expect(ledger[ledger.length - 1].summary).toBe(`step-${MAX_ACTION_LEDGER_ENTRIES + 24}`);
  });
});

describe('formatActionLedgerMarkdown', () => {
  it('formats empty and factual ledger entries accurately', () => {
    const emptyMd = formatActionLedgerMarkdown('http://localhost:5173', []);
    expect(emptyMd).toContain('### 内置浏览器操作轨迹');
    expect(emptyMd).toContain('页面：http://localhost:5173');
    expect(emptyMd).toContain('记录数：0');
    expect(emptyMd).toContain('暂无浏览器操作记录');

    const ts = new Date(2026, 10, 28, 9, 5, 7).getTime();
    const md = formatActionLedgerMarkdown('http://localhost:5173/app', [
      makeLedgerEntry({
        id: 'e1',
        actor_label: 'Codex',
        tool: 'lab_browser_click',
        summary: '点击提交',
        phase: 'done',
        rect: { x: 40, y: 80, width: 100, height: 32 },
        timestamp_ms: ts,
      }),
      makeLedgerEntry({
        id: 'e2',
        actor_label: 'Claude',
        tool: 'lab_browser_navigate',
        summary: '跳转到设置页',
        phase: 'error',
        rect: null,
        timestamp_ms: ts + 1000,
      }),
    ]);

    expect(md).toContain('- [09:05:07] [已完成] Codex `lab_browser_click` — 点击提交 `(40, 80) 100×32`');
    expect(md).toContain('- [09:05:08] [失败] Claude `lab_browser_navigate` — 跳转到设置页');
    expect(md).not.toContain('跳转到设置页 `(');
  });
});

describe('BrowserActionLedger component', () => {
  it('filters by phase and optional multi-actor filter, sends markdown, clears, and reports hover rects', () => {
    const ts = new Date(2026, 10, 28, 14, 20, 5).getTime();
    const entries: BrowserActionLedgerEntry[] = [
      makeLedgerEntry({
        id: 'a1',
        actor_label: 'Codex',
        tool: 'lab_browser_navigate',
        summary: '打开主页',
        phase: 'running',
        rect: null,
        timestamp_ms: ts,
      }),
      makeLedgerEntry({
        id: 'a2',
        actor_label: 'Claude',
        tool: 'lab_browser_click',
        summary: '点击筛选按钮',
        phase: 'done',
        rect: { x: 16, y: 32, width: 88, height: 28 },
        timestamp_ms: ts + 2000,
      }),
      makeLedgerEntry({
        id: 'a3',
        actor_label: 'Codex',
        tool: 'lab_browser_type',
        summary: '表单提交超时',
        phase: 'error',
        rect: { x: 200, y: 400, width: 140, height: 40 },
        timestamp_ms: ts + 4000,
      }),
    ];

    const onClear = vi.fn();
    const onSendToChat = vi.fn();
    const onHoverRect = vi.fn();

    render(
      <BrowserActionLedger
        entries={entries}
        pageUrl="http://localhost:3000"
        onClear={onClear}
        onSendToChat={onSendToChat}
        onHoverRect={onHoverRect}
      />,
    );

    const list = screen.getByRole('list', { name: '浏览器操作轨迹列表' });
    expect(within(list).getAllByRole('listitem')).toHaveLength(3);
    expect(screen.getByText('(16, 32) 88×28')).toBeInTheDocument();

    // Multi-actor filter appears because there are 2 distinct actors (Codex & Claude)
    const actorGroup = screen.getByRole('group', { name: 'Agent 筛选' });
    expect(within(actorGroup).getByRole('button', { name: 'Codex' })).toBeInTheDocument();
    expect(within(actorGroup).getByRole('button', { name: 'Claude' })).toBeInTheDocument();

    // Hover row with rect triggers onHoverRect
    const secondRow = within(list).getAllByRole('listitem')[1];
    fireEvent.mouseEnter(secondRow);
    expect(onHoverRect).toHaveBeenCalledWith({ x: 16, y: 32, width: 88, height: 28 });
    fireEvent.mouseLeave(secondRow);
    expect(onHoverRect).toHaveBeenLastCalledWith(null);

    // Filter by phase: 失败
    const phaseGroup = screen.getByRole('group', { name: '操作状态筛选' });
    fireEvent.click(within(phaseGroup).getByRole('button', { name: '失败' }));
    expect(within(screen.getByRole('list', { name: '浏览器操作轨迹列表' })).getAllByRole('listitem')).toHaveLength(1);
    expect(screen.getByText('表单提交超时')).toBeInTheDocument();

    // Send filtered markdown to chat
    fireEvent.click(screen.getByRole('button', { name: /轨迹发到对话/ }));
    expect(onSendToChat).toHaveBeenCalledTimes(1);
    const sent = onSendToChat.mock.calls[0][0] as string;
    expect(sent).toContain('记录数：1');
    expect(sent).toContain('表单提交超时');
    expect(sent).not.toContain('点击筛选按钮');

    // Filter back to all + filter by actor Claude
    fireEvent.click(within(phaseGroup).getByRole('button', { name: '全部' }));
    fireEvent.click(within(actorGroup).getByRole('button', { name: 'Claude' }));
    expect(within(screen.getByRole('list', { name: '浏览器操作轨迹列表' })).getAllByRole('listitem')).toHaveLength(1);
    expect(screen.getByText('点击筛选按钮')).toBeInTheDocument();

    // Clear ledger
    fireEvent.click(screen.getByRole('button', { name: /清空记录/ }));
    expect(onClear).toHaveBeenCalledTimes(1);
  });

  it('hides actor filter when only one actor exists', () => {
    render(
      <BrowserActionLedger
        entries={[makeLedgerEntry({ id: 'only-1', actor_label: 'Codex' })]}
      />,
    );
    expect(screen.queryByRole('group', { name: 'Agent 筛选' })).not.toBeInTheDocument();
  });
});

describe('BrowserDiagnosticsDrawer 操作轨迹 tab integration', () => {
  it('renders the third 操作轨迹 tab with accurate counts and wires clear & send callbacks', () => {
    const onClearActionLedger = vi.fn();
    const onSendActionLedgerToChat = vi.fn();
    const entries = [
      makeLedgerEntry({ id: 'd1', phase: 'done', summary: '读取页面标题' }),
      makeLedgerEntry({ id: 'd2', phase: 'error', summary: '找不到元素 #submit' }),
    ];

    render(
      <BrowserDiagnosticsDrawer
        open
        pageUrl="http://localhost:5173"
        consoleEntries={[]}
        networkEntries={[]}
        actionLedger={entries}
        onRefresh={vi.fn()}
        onClear={vi.fn()}
        onClearActionLedger={onClearActionLedger}
        onClose={vi.fn()}
        onSendActionLedgerToChat={onSendActionLedgerToChat}
      />,
    );

    const actionsTab = screen.getByRole('tab', { name: /操作轨迹/ });
    expect(actionsTab).toHaveTextContent('2');
    expect(actionsTab).toHaveTextContent('1');

    fireEvent.click(actionsTab);
    expect(actionsTab).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('读取页面标题')).toBeInTheDocument();
    expect(screen.getByText('找不到元素 #submit')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /轨迹发到对话/ }));
    expect(onSendActionLedgerToChat).toHaveBeenCalledTimes(1);
    expect(onSendActionLedgerToChat.mock.calls[0][0]).toContain('找不到元素 #submit');

    fireEvent.click(screen.getByRole('button', { name: /清空记录/ }));
    expect(onClearActionLedger).toHaveBeenCalledTimes(1);
  });

  it('remains backward-compatible when actionLedger prop is omitted', () => {
    render(
      <BrowserDiagnosticsDrawer
        open
        pageUrl="http://localhost:5173"
        consoleEntries={[]}
        networkEntries={[]}
        onRefresh={vi.fn()}
        onClear={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const actionsTab = screen.getByRole('tab', { name: /操作轨迹/ });
    expect(actionsTab).toHaveTextContent('0');
    fireEvent.click(actionsTab);
    expect(screen.getByText('还没有操作记录')).toBeInTheDocument();
  });
});

describe('useBrowserSession factual actionLedger observation', () => {
  it('never fabricates entries and records real status.last_agent_action & SSE agent_action events', async () => {
    const tStatus = 1_700_000_010_000;
    const tSse = 1_700_000_020_000;

    const statusPayload = {
      available: true,
      browsers: [{ id: 'chrome', label: 'Chrome', path: '/chrome' }],
      running: true,
      control_mode: 'shared',
      active_tab_id: 'tab-1',
      tabs: [{ id: 'tab-1', title: 'App', url: 'http://localhost:5173' }],
      last_agent_action: {
        tab_id: 'tab-1',
        actor_label: 'Codex',
        tool: 'lab_browser_navigate',
        summary: '加载本地预览',
        phase: 'done',
        timestamp_ms: tStatus,
      },
      allowed_origins: [],
    };

    const sseChunks = [
      `event: agent_action\ndata: ${JSON.stringify({
        tab_id: 'tab-1',
        actor_label: 'Claude',
        tool: 'lab_browser_click',
        summary: '点击导出按钮',
        rect: [12, 24, 90, 30],
        phase: 'running',
        timestamp_ms: tSse,
      })}\n\n`,
      `event: agent_action\ndata: ${JSON.stringify({
        tab_id: 'tab-1',
        actor_label: 'Claude',
        tool: 'lab_browser_click',
        summary: '点击导出按钮',
        phase: 'done',
        timestamp_ms: tSse,
      })}\n\n`,
    ];

    const transport: typeof fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === 'string' ? input : input.toString();
      if (url.endsWith('/status')) {
        return new Response(JSON.stringify(statusPayload), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/diagnostics')) {
        return new Response(JSON.stringify({ console: [], network: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/stream')) {
        return makeSseResponse(sseChunks);
      }
      return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const { result, unmount } = renderHook(() =>
      useBrowserSession({
        projectId: 'proj-1',
        conversationId: 'conv-1',
        visible: true,
        transport,
      }),
    );

    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(2);
    });

    const navEntry = result.current.actionLedger.find(item => item.tool === 'lab_browser_navigate');
    const clickEntry = result.current.actionLedger.find(item => item.tool === 'lab_browser_click');

    expect(navEntry?.phase).toBe('done');
    expect(navEntry?.summary).toBe('加载本地预览');
    expect(clickEntry?.phase).toBe('done');
    expect(clickEntry?.actor_label).toBe('Claude');
    expect(clickEntry?.rect).toEqual({ x: 12, y: 24, width: 90, height: 30 });

    // Highlighted rect hook works & clears when clearing ledger
    result.current.setHighlightedActionRect({ x: 12, y: 24, width: 90, height: 30 });
    await waitFor(() => {
      expect(result.current.highlightedActionRect).toEqual({ x: 12, y: 24, width: 90, height: 30 });
    });

    result.current.clearActionLedger();
    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(0);
      expect(result.current.highlightedActionRect).toBeNull();
    });

    unmount();
  });

  it('hydrates persisted actions from GET /browser/actions, merges cleanly with live SSE, re-hydrates on project switch, and syncs DELETE /browser/actions', async () => {
    const tPersisted = 1_700_000_005_000;
    const tSse = 1_700_000_025_000;
    const tProj2 = 1_700_000_050_000;

    let resolveProj1Actions!: (response: Response) => void;
    const proj1ActionsDeferred = new Promise<Response>(resolve => {
      resolveProj1Actions = resolve;
    });

    const deleteCalls: string[] = [];

    const transport: typeof fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input.toString();
      const method = (init?.method ?? 'GET').toUpperCase();

      if (url.endsWith('/actions') || url.includes('/actions?')) {
        if (method === 'DELETE') {
          deleteCalls.push(url);
          return new Response(JSON.stringify({ cleared: 2 }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        if (url.includes('/projects/proj-1/')) {
          return proj1ActionsDeferred;
        }
        return new Response(
          JSON.stringify({
            actions: [
              {
                id: `tab-2\u0000${tProj2}\u0000lab_browser_navigate\u0000打开项目二主页`,
                tab_id: 'tab-2',
                actor_label: 'Codex',
                tool: 'lab_browser_navigate',
                summary: '打开项目二主页',
                phase: 'done',
                rect: [5, 10, 80, 24],
                timestamp_ms: tProj2,
                updated_at_ms: tProj2 + 30,
              },
            ],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.endsWith('/status')) {
        const isProj2 = url.includes('/projects/proj-2/');
        return new Response(
          JSON.stringify({
            available: true,
            browsers: [{ id: 'chrome', label: 'Chrome', path: '/chrome' }],
            running: true,
            control_mode: 'shared',
            active_tab_id: isProj2 ? 'tab-2' : 'tab-1',
            tabs: [{ id: isProj2 ? 'tab-2' : 'tab-1', title: 'App', url: 'http://localhost:5173' }],
            allowed_origins: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/diagnostics')) {
        return new Response(JSON.stringify({ console: [], network: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/stream')) {
        if (url.includes('/projects/proj-1/')) {
          return makeSseResponse([
            `event: agent_action\ndata: ${JSON.stringify({
              tab_id: 'tab-1',
              actor_label: 'Claude',
              tool: 'lab_browser_click',
              summary: '实时点击提交',
              rect: [100, 200, 90, 32],
              phase: 'done',
              timestamp_ms: tSse,
            })}\n\n`,
          ]);
        }
        return makeSseResponse([]);
      }
      return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const { result, rerender, unmount } = renderHook(
      ({ projectId }) =>
        useBrowserSession({
          projectId,
          conversationId: 'conv-1',
          visible: true,
          transport,
        }),
      { initialProps: { projectId: 'proj-1' } },
    );

    // Live SSE arrives BEFORE GET /browser/actions resolves.
    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(1);
    });
    expect(result.current.actionLedger[0].summary).toBe('实时点击提交');

    // Now GET /browser/actions resolves with an older persisted entry (tuple rect) + duplicate of live SSE entry.
    resolveProj1Actions(
      new Response(
        JSON.stringify({
          actions: [
            {
              id: `tab-1\u0000${tPersisted}\u0000lab_browser_navigate\u0000先前打开的页面`,
              tab_id: 'tab-1',
              actor_label: 'Codex',
              tool: 'lab_browser_navigate',
              summary: '先前打开的页面',
              phase: 'done',
              rect: [12, 24, 140, 36],
              timestamp_ms: tPersisted,
              updated_at_ms: tPersisted + 40,
            },
            {
              id: `tab-1\u0000${tSse}\u0000lab_browser_click\u0000实时点击提交`,
              tab_id: 'tab-1',
              actor_label: 'Claude',
              tool: 'lab_browser_click',
              summary: '实时点击提交',
              phase: 'done',
              rect: [100, 200, 90, 32],
              timestamp_ms: tSse,
              updated_at_ms: tSse,
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );

    // Both persisted & live SSE entries coexist in chronological order without duplication.
    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(2);
    });
    expect(result.current.actionLedger[0].summary).toBe('先前打开的页面');
    expect(result.current.actionLedger[0].rect).toEqual({ x: 12, y: 24, width: 140, height: 36 });
    expect(result.current.actionLedger[0].updated_at_ms).toBe(tPersisted + 40);
    expect(result.current.actionLedger[1].summary).toBe('实时点击提交');

    // Clear syncs with DELETE /browser/actions.
    result.current.clearActionLedger();
    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(0);
      expect(deleteCalls).toEqual(['/api/v1/projects/proj-1/conversations/conv-1/browser/actions']);
    });

    // Switching projects resets and hydrates the new project's persisted ledger.
    rerender({ projectId: 'proj-2' });
    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(1);
      expect(result.current.actionLedger[0].summary).toBe('打开项目二主页');
    });
    expect(result.current.actionLedger[0].rect).toEqual({ x: 5, y: 10, width: 80, height: 24 });

    unmount();
  });

  it('degrades gracefully when GET/DELETE /browser/actions return 404', async () => {
    const tAction = 1_700_000_030_000;
    const transport: typeof fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === 'string' ? input : input.toString();
      if (url.endsWith('/actions') || url.includes('/actions?')) {
        return new Response(JSON.stringify({ error: { code: 'not_found', message: 'not found' } }), {
          status: 404,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/status')) {
        return new Response(
          JSON.stringify({
            available: true,
            browsers: [],
            running: true,
            control_mode: 'shared',
            active_tab_id: 'tab-1',
            tabs: [{ id: 'tab-1', title: 'App', url: 'http://localhost:5173' }],
            allowed_origins: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/diagnostics')) {
        return new Response(JSON.stringify({ console: [], network: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/stream')) {
        return makeSseResponse([
          `event: agent_action\ndata: ${JSON.stringify({
            tab_id: 'tab-1',
            actor_label: 'Codex',
            tool: 'lab_browser_click',
            summary: '降级模式下仍保留实时事件',
            phase: 'done',
            timestamp_ms: tAction,
          })}\n\n`,
        ]);
      }
      return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const { result, unmount } = renderHook(() =>
      useBrowserSession({
        projectId: 'proj-404',
        visible: true,
        transport,
      }),
    );

    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(1);
    });
    expect(result.current.actionLedger[0].summary).toBe('降级模式下仍保留实时事件');
    expect(result.current.error).toBeNull();

    result.current.clearActionLedger();
    await waitFor(() => {
      expect(result.current.actionLedger).toHaveLength(0);
    });
    expect(result.current.error).toBeNull();

    unmount();
  });

  it('ignores a stale pre-clear GET /browser/actions response that resolves after clearActionLedger()', async () => {
    let resolveDelayedActions!: (response: Response) => void;
    const delayedActions = new Promise<Response>(resolve => {
      resolveDelayedActions = resolve;
    });

    const transport: typeof fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input.toString();
      const method = (init?.method ?? 'GET').toUpperCase();
      if (url.endsWith('/actions')) {
        if (method === 'DELETE') {
          return new Response(JSON.stringify({ cleared: 1 }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return delayedActions;
      }
      if (url.endsWith('/status')) {
        return new Response(
          JSON.stringify({
            available: true,
            browsers: [],
            running: true,
            control_mode: 'shared',
            active_tab_id: 'tab-1',
            tabs: [{ id: 'tab-1', title: 'App', url: 'http://localhost:5173' }],
            allowed_origins: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/diagnostics')) {
        return new Response(JSON.stringify({ console: [], network: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/stream')) {
        return makeSseResponse([]);
      }
      return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const { result, unmount } = renderHook(() =>
      useBrowserSession({
        projectId: 'proj-race',
        visible: true,
        transport,
      }),
    );

    await waitFor(() => {
      expect(result.current.status?.running).toBe(true);
    });

    // User clears before initial GET /actions resolves.
    result.current.clearActionLedger();

    resolveDelayedActions(
      new Response(
        JSON.stringify({
          actions: [
            {
              id: 'tab-1\u00001000\u0000lab_browser_click\u0000过期动作',
              tab_id: 'tab-1',
              actor_label: 'Codex',
              tool: 'lab_browser_click',
              summary: '过期动作',
              phase: 'done',
              timestamp_ms: 1000,
              updated_at_ms: 1000,
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );

    await new Promise(resolve => window.setTimeout(resolve, 20));
    expect(result.current.actionLedger).toHaveLength(0);

    unmount();
  });

  it('BrowserApi listActions/clearActions and listBrowserActions/clearBrowserActions construct exact URLs and normalize tuple rects', async () => {
    const calls: Array<{ url: string; method: string }> = [];
    const transport: typeof fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input.toString();
      const method = (init?.method ?? 'GET').toUpperCase();
      calls.push({ url, method });
      if (method === 'DELETE') {
        return new Response(JSON.stringify({ cleared: 3 }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response(
        JSON.stringify({
          actions: [
            {
              id: 'tab-9\u0000100\u0000lab_browser_click\u0000点击',
              tab_id: 'tab-9',
              actor_label: 'Codex',
              tool: 'lab_browser_click',
              summary: '点击',
              phase: 'done',
              rect: [1, 2, 30, 40],
              timestamp_ms: 100,
              updated_at_ms: 120,
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      );
    });

    const projectApi = new BrowserApi('proj-x', null, 'tok-1', transport);
    const listedAll = await projectApi.listActions();
    const listedTab = await projectApi.listBrowserActions('tab-9');
    const clearedAll = await projectApi.clearActions();
    const clearedTab = await projectApi.clearBrowserActions('tab-9');

    expect(listedAll.actions).toEqual([
      {
        id: 'tab-9\u0000100\u0000lab_browser_click\u0000点击',
        tab_id: 'tab-9',
        actor_label: 'Codex',
        tool: 'lab_browser_click',
        summary: '点击',
        phase: 'done',
        rect: { x: 1, y: 2, width: 30, height: 40 },
        timestamp_ms: 100,
        updated_at_ms: 120,
      },
    ]);
    expect(listedTab.actions).toHaveLength(1);
    expect(clearedAll).toEqual({ cleared: 3 });
    expect(clearedTab).toEqual({ cleared: 3 });
    expect(calls).toEqual([
      { url: '/api/v1/projects/proj-x/browser/actions', method: 'GET' },
      { url: '/api/v1/projects/proj-x/browser/actions?tab_id=tab-9', method: 'GET' },
      { url: '/api/v1/projects/proj-x/browser/actions', method: 'DELETE' },
      { url: '/api/v1/projects/proj-x/browser/actions?tab_id=tab-9', method: 'DELETE' },
    ]);
  });
});

describe('BrowserReferenceTray design-mode quick-intent chips', () => {
  it('toggles design intent instructions cleanly without clobbering existing user text', () => {
    const styleIntent = DESIGN_QUICK_INTENTS[0];
    const layoutIntent = DESIGN_QUICK_INTENTS[1];

    const withUserText = '按钮颜色偏淡';
    const afterStyle = toggleDesignIntentInNote(withUserText, styleIntent);
    expect(afterStyle).toContain('按钮颜色偏淡');
    expect(hasDesignIntentInNote(afterStyle, styleIntent)).toBe(true);

    const afterBoth = toggleDesignIntentInNote(afterStyle, layoutIntent);
    expect(afterBoth).toContain('按钮颜色偏淡');
    expect(hasDesignIntentInNote(afterBoth, styleIntent)).toBe(true);
    expect(hasDesignIntentInNote(afterBoth, layoutIntent)).toBe(true);

    // Toggle first chip off: preserves both user text and second chip
    const afterRemoveStyle = toggleDesignIntentInNote(afterBoth, styleIntent);
    expect(afterRemoveStyle).toContain('按钮颜色偏淡');
    expect(hasDesignIntentInNote(afterRemoveStyle, styleIntent)).toBe(false);
    expect(hasDesignIntentInNote(afterRemoveStyle, layoutIntent)).toBe(true);

    // Toggle second chip off: restores original user text cleanly
    const restored = toggleDesignIntentInNote(afterRemoveStyle, layoutIntent);
    expect(restored).toBe('按钮颜色偏淡');
  });

  it('renders rect metadata badge, quick-intent chips, single-element cite, and cite-all', () => {
    const onCiteAll = vi.fn();
    const onCiteOne = vi.fn();

    function Harness() {
      const [refs, setRefs] = useState<BrowserPickedReference[]>([
        makePickedRef({ id: 'ref-1', note: '保留主按钮文案' }),
        makePickedRef({
          id: 'ref-2',
          result: {
            selector: 'nav.top-nav',
            tag: 'NAV',
            text: '导航栏',
            outer_html_excerpt: '<nav class="top-nav">导航栏</nav>',
            rect: { x: 0, y: 0, width: 1280, height: 56 },
          },
        }),
      ]);

      return (
        <BrowserReferenceTray
          references={refs}
          highlightedId={null}
          onHighlight={vi.fn()}
          onUpdateNote={(id, note) =>
            setRefs(prev => prev.map(item => (item.id === id ? { ...item, note } : item)))
          }
          onRemove={id => setRefs(prev => prev.filter(item => item.id !== id))}
          onClear={() => setRefs([])}
          onCiteAll={onCiteAll}
          onCiteOne={onCiteOne}
        />
      );
    }

    render(<Harness />);

    // Compact size/position metadata badges
    expect(screen.getByText('120×36 @ 48,211')).toBeInTheDocument();
    expect(screen.getByText('1280×56 @ 0,0')).toBeInTheDocument();

    // Quick-intent chips append to existing note without clobbering
    const firstIntentGroup = screen.getByRole('group', { name: '元素 button.primary-cta 的设计意图' });
    const styleChip = within(firstIntentGroup).getByRole('button', { name: '调整样式' });
    const a11yChip = within(firstIntentGroup).getByRole('button', { name: '无障碍检查' });
    expect(styleChip).toHaveAttribute('aria-pressed', 'false');

    fireEvent.click(styleChip);
    expect(styleChip).toHaveAttribute('aria-pressed', 'true');

    const noteInput = screen.getByLabelText('元素 button.primary-cta 的补充说明') as HTMLInputElement;
    expect(noteInput.value).toContain('保留主按钮文案');
    expect(noteInput.value).toContain('调整样式');

    fireEvent.click(a11yChip);
    expect(a11yChip).toHaveAttribute('aria-pressed', 'true');
    expect(noteInput.value).toContain('无障碍检查');

    // Toggle style chip off keeps user text + a11y instruction
    fireEvent.click(styleChip);
    expect(styleChip).toHaveAttribute('aria-pressed', 'false');
    expect(noteInput.value).toContain('保留主按钮文案');
    expect(noteInput.value).toContain('无障碍检查');
    expect(noteInput.value).not.toContain('调整样式');

    // Single-element cite button cites only that element
    fireEvent.click(screen.getByRole('button', { name: 'button.primary-cta 发到对话' }));
    expect(onCiteOne).toHaveBeenCalledTimes(1);
    expect(onCiteOne.mock.calls[0][0]).toBe('ref-1');
    expect(onCiteOne.mock.calls[0][1]).toContain('button.primary-cta');
    expect(onCiteOne.mock.calls[0][1]).not.toContain('nav.top-nav');
    expect(onCiteOne.mock.calls[0][2]).toEqual(['attachments/pick-1.png']);

    // Cite-all button remains prominent and cites all elements
    fireEvent.click(screen.getByRole('button', { name: /全部发到对话/ }));
    expect(onCiteAll).toHaveBeenCalledTimes(1);
    expect(onCiteAll.mock.calls[0][0]).toContain('button.primary-cta');
    expect(onCiteAll.mock.calls[0][0]).toContain('nav.top-nav');
  });
});

describe('P1 #7 browser scope reset and sensitive URL redaction', () => {
  it('clears picked references, highlightedReferenceId, and transient flags on projectId switch and ignores stale post-await responses', async () => {
    let pickCallCount = 0;
    let resolveStalePick!: (response: Response) => void;
    let resolveStaleScreenshot!: (response: Response) => void;
    let resolveStaleNavigate!: (response: Response) => void;
    const stalePickPromise = new Promise<Response>(resolve => { resolveStalePick = resolve; });
    const staleScreenshotPromise = new Promise<Response>(resolve => { resolveStaleScreenshot = resolve; });
    const staleNavigatePromise = new Promise<Response>(resolve => { resolveStaleNavigate = resolve; });

    const transport: typeof fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = typeof input === 'string' ? input : input.toString();
      const isProj2 = url.includes('/projects/proj-2/');

      if (url.endsWith('/status')) {
        return new Response(
          JSON.stringify({
            available: true,
            browsers: [{ id: 'chrome', label: 'Chrome', path: '/chrome' }],
            running: true,
            control_mode: 'shared',
            active_tab_id: isProj2 ? 'tab-2' : 'tab-1',
            tabs: [
              {
                id: isProj2 ? 'tab-2' : 'tab-1',
                title: isProj2 ? 'Project 2' : 'Project 1',
                url: isProj2 ? 'http://localhost:5173/p2' : 'http://localhost:5173/p1',
              },
            ],
            allowed_origins: [],
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        );
      }
      if (url.includes('/actions')) {
        return new Response(JSON.stringify({ actions: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.includes('/diagnostics')) {
        return new Response(JSON.stringify({ console: [], network: [] }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      if (url.endsWith('/stream')) {
        return makeSseResponse([]);
      }
      if (url.endsWith('/pick')) {
        pickCallCount += 1;
        if (pickCallCount === 1) {
          return new Response(
            JSON.stringify({
              selector: 'button.submit-p1',
              tag: 'BUTTON',
              text: '提交 P1',
              outer_html_excerpt: '<button class="submit-p1">提交 P1</button>',
              rect: { x: 10, y: 20, width: 100, height: 32 },
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } },
          );
        }
        return stalePickPromise;
      }
      if (url.endsWith('/screenshot')) {
        return staleScreenshotPromise;
      }
      if (url.endsWith('/navigate')) {
        return staleNavigatePromise;
      }
      return new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } });
    });

    const { result, rerender, unmount } = renderHook(
      ({ projectId }) =>
        useBrowserSession({
          projectId,
          conversationId: 'conv-1',
          visible: true,
          transport,
        }),
      { initialProps: { projectId: 'proj-1' } },
    );

    await waitFor(() => {
      expect(result.current.activeTabId).toBe('tab-1');
    });

    // Pick one element in proj-1 so references & highlightedReferenceId are populated.
    const firstPicked = await result.current.pickAt(12, 24);
    expect(firstPicked).not.toBeNull();
    await waitFor(() => {
      expect(result.current.references).toHaveLength(1);
      expect(result.current.highlightedReferenceId).toBe(firstPicked!.id);
    });

    // Trigger in-flight pick, screenshot, and navigation on proj-1 before switching projects.
    const stalePickCall = result.current.pickAt(50, 60);
    const staleShotCall = result.current.captureScreenshot();
    const staleNavCall = result.current.navigate('http://localhost:5173/p1-next');
    await waitFor(() => {
      expect(result.current.picking).toBe(true);
      expect(result.current.capturing).toBe(true);
      expect(result.current.busyNavigation).toBe(true);
    });

    // Switch to proj-2 -> references, highlight, and transient busy flags reset immediately.
    rerender({ projectId: 'proj-2' });
    await waitFor(() => {
      expect(result.current.activeTabId).toBe('tab-2');
    });
    expect(result.current.references).toEqual([]);
    expect(result.current.highlightedReferenceId).toBeNull();
    expect(result.current.picking).toBe(false);
    expect(result.current.capturing).toBe(false);
    expect(result.current.shuttingDown).toBe(false);
    expect(result.current.busyNavigation).toBe(false);

    // Resolve stale proj-1 requests after switching to proj-2 -> nothing leaks into proj-2.
    resolveStalePick(
      new Response(
        JSON.stringify({
          selector: 'div.stale-p1',
          tag: 'DIV',
          text: '过期元素',
          outer_html_excerpt: '<div class="stale-p1">过期元素</div>',
          rect: { x: 1, y: 2, width: 30, height: 10 },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );
    resolveStaleScreenshot(
      new Response(
        JSON.stringify({
          path: 'attachments/stale-p1.png',
          url: 'http://localhost:5173/p1',
          title: 'Project 1',
          width: 1280,
          height: 720,
          bytes: 1024,
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );
    resolveStaleNavigate(
      new Response(
        JSON.stringify({
          tab: { id: 'tab-1', title: 'Stale P1 Nav', url: 'http://localhost:5173/p1-next' },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );

    expect(await stalePickCall).toBeNull();
    expect(await staleShotCall).toBeNull();
    await staleNavCall;
    await new Promise(resolve => window.setTimeout(resolve, 20));

    expect(result.current.references).toEqual([]);
    expect(result.current.highlightedReferenceId).toBeNull();
    expect(result.current.activeTabId).toBe('tab-2');
    expect(result.current.activeTab?.url).toBe('http://localhost:5173/p2');
    expect(result.current.notice).toBeNull();
    expect(result.current.error).toBeNull();

    unmount();
  });

  it('redacts sensitive query params in pageUrl, console entry.url, and network rows while preserving non-sensitive params', () => {
    const markdown = formatDiagnosticsForAssistant(
      'http://localhost:5173/dashboard?token=secret123&api_key=abc&tab=overview#access_token=fragSecret',
      [
        {
          id: 'c-1',
          level: 'error',
          text: 'Uncaught TypeError: Cannot read properties of undefined',
          url: 'http://localhost:5173/assets/app.js?token=secret123&api_key=abc&tab=overview#fragToken',
          line: 42,
          column: 7,
          timestamp_ms: 1_700_000_000_000,
        },
      ],
      [
        {
          id: 'n-1',
          method: 'GET',
          url: 'http://localhost:5173/api/items?token=secret123&api_key=abc&tab=overview',
          status: 500,
          status_text: 'Internal Server Error',
          timestamp_ms: 1_700_000_000_100,
        },
      ],
    );

    expect(markdown).toContain('- 页面：http://localhost:5173/dashboard?token=***&api_key=***&tab=overview');
    expect(markdown).toContain(
      '(http://localhost:5173/assets/app.js?token=***&api_key=***&tab=overview:42:7)',
    );
    expect(markdown).toContain('`/api/items?token=***&api_key=***&tab=overview`');
    expect(markdown).not.toContain('secret123');
    expect(markdown).not.toContain('api_key=abc');
    expect(markdown).not.toContain('fragSecret');
    expect(markdown).not.toContain('fragToken');

    // Direct helper checks for credentials, relative URLs, and clean origins.
    expect(redactSensitiveUrl('https://alice:hunter2@example.com/run?sig=deadbeef&tab=overview')).toBe(
      'https://example.com/run?sig=***&tab=overview',
    );
    expect(redactSensitiveUrl('/runs/42?password=pw1&session=s1&tab=overview#hash')).toBe(
      '/runs/42?password=***&session=***&tab=overview',
    );
    expect(redactSensitiveUrl('http://localhost:5173')).toBe('http://localhost:5173');
    expect(redactSensitiveUrl('')).toBe('');
  });
});
