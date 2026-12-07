import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { instances, project, worker } from '../test/chatFixtures';
import { activity, executorPlan, feedInstances, T0, turnView } from '../test/feedFixtures';
import { task } from '../test/fixtures';
import type { TurnItem } from './feed/feedStore';
import type { FeedResponse } from './feed/types';
import { WATERFALL_VIEWBOX_HEIGHT, WATERFALL_VIEWBOX_WIDTH } from './RunTraceWaterfall';
import { TranscriptProvider } from './transcript/context';
import TurnBlock from './transcript/TurnBlock';
import WorkerDetail from './WorkerDetail';

const renderMessage = vi.fn((message: { text: string }) => <p>{message.text}</p>);

const sourceFile = (relFromChat: string) => (
  existsSync(resolve(process.cwd(), 'src/chat', relFromChat))
    ? resolve(process.cwd(), 'src/chat', relFromChat)
    : resolve(process.cwd(), 'web/src/chat', relFromChat)
);

function reply(overrides: Partial<FeedResponse> = {}): FeedResponse {
  return { rev: '0', more: false, messages: [], activities: [], turns: [], runs: [], ...overrides };
}

let convSeq = 0;
function mockWorkerBackend(feedReply: FeedResponse) {
  const conversationId = `trace-wiring-conv-${++convSeq}`;
  const api = new ApiClient('key', undefined, 'p', conversationId);
  const child = new ApiClient('key', undefined, 'p', conversationId);
  vi.spyOn(api, 'forProject').mockReturnValue(child);
  vi.spyOn(api, 'uiDrafts').mockResolvedValue({ project_id: 'p', conversation_id: conversationId, items: [] });
  vi.spyOn(api, 'saveUiDraft').mockImplementation(async (_projectId, body) => ({
    project_id: 'p',
    conversation_id: conversationId,
    draft: {
      kind: body.kind,
      key: body.key,
      version: String(Number(body.expected_version) + 1),
      write_id: body.write_id,
      value: body.value,
      updated_at_ms: '1',
    },
  }));
  vi.spyOn(child, 'task').mockResolvedValue(task());
  vi.spyOn(api, 'feed').mockResolvedValue(feedReply);
  return { api };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe('TurnBlock ToolCallGroupSummary wiring', () => {
  it('omits ToolCallGroupSummary for fewer than 2 tool activities or reasoning/plan-only turns', () => {
    const singleTool: TurnItem[] = [
      { kind: 'activity', activity: activity({ id: 'a1', kind: 'read', tool_name: 'Read', summary: 'README.md' }) },
      { kind: 'activity', activity: activity({ id: 'r1', kind: 'reasoning', tool_name: 'reasoning', summary: '思考中' }) },
      { kind: 'activity', activity: executorPlan },
    ];
    const { container } = render(
      <TranscriptProvider instances={feedInstances}>
        <TurnBlock turn={turnView()} items={singleTool} report={null} renderMessage={renderMessage} />
      </TranscriptProvider>,
    );

    expect(container.querySelector('.tcgs-root')).toBeNull();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('renders ToolCallGroupSummary collapsed for >= 2 observed tool calls, expands breakdown, and focuses the matching ActivityRow on click', async () => {
    const user = userEvent.setup();
    const readAct = activity({
      id: 'act-read',
      order: '1',
      kind: 'read',
      tool_name: 'Read',
      summary: 'src/app.ts',
      started_at_ms: T0 + 100,
      ended_at_ms: T0 + 250,
      output_preview: { text: 'export const app = true;', truncated: false, total_bytes: 24 },
    });
    const editAct = activity({
      id: 'act-edit',
      order: '2',
      kind: 'file_change',
      tool_name: 'Edit',
      summary: 'src/app.ts',
      files: [{ path: 'src/app.ts', hidden: false, change: 'modified', additions: 4, deletions: 1, detail_id: null }],
      started_at_ms: T0 + 300,
      ended_at_ms: T0 + 600,
    });
    const cmdAct = activity({
      id: 'act-cmd',
      order: '3',
      kind: 'command',
      tool_name: 'Bash',
      summary: 'npm test',
      exit_code: 0,
      duration: { ms: 550, source: 'native' },
      started_at_ms: T0 + 700,
      ended_at_ms: T0 + 1250,
      output_preview: { text: 'all green', truncated: false, total_bytes: 9 },
    });

    const items: TurnItem[] = [
      { kind: 'activity', activity: readAct },
      { kind: 'activity', activity: editAct },
      { kind: 'activity', activity: cmdAct },
    ];

    const { container } = render(
      <TranscriptProvider instances={feedInstances}>
        <TurnBlock turn={turnView({ state: 'completed' })} items={items} report={null} renderMessage={renderMessage} />
      </TranscriptProvider>,
    );

    // Compact summary pill is collapsed by default when all done (150 + 300 + 550 = 1000ms => 1.0s).
    const summarySection = screen.getByRole('region', { name: '分析实例本轮操作摘要' });
    const trigger = within(summarySection).getByRole('button', { name: /已执行 3 项操作 · 读取 1 · 编辑 1 · 命令 1/ });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(within(summarySection).getByText('1.0s')).toBeVisible();
    expect(container.querySelector('details.turn-process')).not.toHaveAttribute('open');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // Expanding shows the dense breakdown.
    await user.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    const listItems = within(summarySection).getAllByRole('listitem');
    expect(listItems).toHaveLength(3);

    // Clicking an item opens the collapsed turn-process disclosure and expands/focuses that ActivityRow.
    await user.click(within(summarySection).getByRole('button', { name: /Bash.*npm test/ }));
    expect(container.querySelector('details.turn-process')).toHaveAttribute('open');
    const cmdAnchor = container.querySelector<HTMLElement>('[data-transcript-anchor="activity:act-cmd"]')!;
    const rowButton = cmdAnchor.querySelector<HTMLButtonElement>('button.activity-trigger')!;
    expect(rowButton).toHaveAttribute('aria-expanded', 'true');
    expect(rowButton).toHaveFocus();
    expect(within(cmdAnchor).getByLabelText('工具输出')).toHaveTextContent('all green');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('tracks live running status honestly without fabricating missing durations', () => {
    const items: TurnItem[] = [
      {
        kind: 'activity',
        activity: activity({
          id: 'live-1',
          order: '1',
          kind: 'read',
          tool_name: 'Read',
          summary: 'notes.md',
          status: 'completed',
          started_at_ms: T0 + 100,
          ended_at_ms: T0 + 150,
        }),
      },
      {
        kind: 'activity',
        activity: activity({
          id: 'live-2',
          order: '2',
          kind: 'command',
          tool_name: 'Bash',
          summary: 'cargo test',
          status: 'started',
          started_at_ms: T0 + 200,
          ended_at_ms: null,
          duration: null,
        }),
      },
    ];

    const { container, rerender } = render(
      <TranscriptProvider instances={feedInstances}>
        <TurnBlock turn={turnView({ state: 'running', ended_at_ms: null })} items={items} report={null} renderMessage={renderMessage} />
      </TranscriptProvider>,
    );

    const summary = screen.getByRole('region', { name: '分析实例本轮操作摘要' });
    expect(summary).toHaveAttribute('data-status', 'running');
    expect(within(summary).getByText('正在执行 2 项操作 · 读取 1 · 命令 1')).toBeVisible();
    expect(within(summary).getByText('进行中 1')).toBeVisible();
    expect(summary.querySelector('.tcgs-duration')).toBeNull();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // Once the owning turn is no longer running, never claim running.
    rerender(
      <TranscriptProvider instances={feedInstances}>
        <TurnBlock turn={turnView({ state: 'accepted', ended_at_ms: null })} items={items} report={null} renderMessage={renderMessage} />
      </TranscriptProvider>,
    );
    expect(summary).toHaveAttribute('data-status', 'done');
    expect(within(summary).getByText('已执行 2 项操作 · 读取 1 · 命令 1')).toBeVisible();
    expect(within(summary).queryByText(/进行中/)).not.toBeInTheDocument();
  });
});

describe('WorkerDetail ToolCallGroupSummary & RunTraceWaterfall wiring', () => {
  it('renders ToolCallGroupSummary in 运行记录 and factual RunTraceWaterfall SVG spans in 运行与控制 with zero [style]', async () => {
    const user = userEvent.setup();
    const scoped = {
      task_id: worker.task_id,
      run_id: worker.run_id,
      role: 'executor' as const,
      instance_id: worker.instance_id!,
    };
    const t1 = turnView({
      ...scoped,
      id: 'turn-trace-1',
      order: '1',
      revision: 1,
      state: 'completed',
      started_at_ms: T0,
      ended_at_ms: T0 + 1000,
    });
    const a1 = activity({
      ...scoped,
      id: 'act-w-read',
      turn_id: t1.id,
      order: '2',
      kind: 'read',
      tool_name: 'Read',
      summary: 'metrics.json',
      status: 'completed',
      started_at_ms: T0 + 100,
      ended_at_ms: T0 + 350,
      output_preview: { text: '{"f1":0.91}', truncated: false, total_bytes: 11 },
    });
    const a2 = activity({
      ...scoped,
      id: 'act-w-cmd',
      turn_id: t1.id,
      order: '3',
      kind: 'command',
      tool_name: 'Bash',
      summary: 'pytest -q',
      status: 'failed',
      exit_code: 1,
      started_at_ms: T0 + 500,
      ended_at_ms: T0 + 1000,
    });

    const { api } = mockWorkerBackend(reply({
      rev: '5',
      turns: [t1],
      activities: [a1, a2],
    }));

    render(
      <WorkerDetail
        api={api}
        projectId="p"
        project={project()}
        connected
        worker={worker}
        instances={instances}
        onClose={vi.fn()}
        onFailure={vi.fn()}
      />,
    );

    // In 运行记录 tab: TurnBlock provides one compact ToolCallGroupSummary (no duplicate wrapper).
    const dialog = screen.getByRole('dialog');
    const transcriptSummary = await screen.findByRole('region', { name: '分析实例本轮操作摘要' });
    expect(within(transcriptSummary).getByText('已执行 2 项操作 · 读取 1 · 命令 1')).toBeVisible();
    expect(within(transcriptSummary).getByText('1 项失败')).toBeVisible();
    expect(dialog.querySelectorAll('.worker-records-pane .tcgs-root')).toHaveLength(1);
    expect(dialog.querySelectorAll('[style]')).toHaveLength(0);

    // Switch to 运行与控制 tab to inspect the collapsible trace section & factual waterfall.
    await user.click(screen.getByRole('tab', { name: '运行与控制' }));
    const waterfall = await screen.findByRole('region', { name: '运行耗时瀑布' });
    expect(within(waterfall).getByText('总计 1.0s')).toBeVisible();
    expect(within(waterfall).getByText('运行轮次 · r1')).toBeVisible();
    expect(within(waterfall).getByText('读取 metrics.json')).toBeVisible();
    expect(within(waterfall).getByText('运行 pytest -q')).toBeVisible();

    const svgs = waterfall.querySelectorAll('svg.rtw-svg');
    expect(svgs).toHaveLength(3);
    for (const svg of svgs) {
      expect(svg.getAttribute('viewBox')).toBe(`0 0 ${WATERFALL_VIEWBOX_WIDTH} ${WATERFALL_VIEWBOX_HEIGHT}`);
    }

    // Exact factual bar coordinates over [T0 .. T0 + 1000]:
    // turn: [0..1000] => x=0, width=240
    // read: [100..350] => x=24, width=60
    // cmd (failed): [500..1000] => x=120, width=120, rtw-bar-error
    const turnBar = waterfall.querySelector<SVGRectElement>('rect[data-span-id="turn:turn-trace-1"]')!;
    const readBar = waterfall.querySelector<SVGRectElement>('rect[data-span-id="activity:act-w-read"]')!;
    const cmdBar = waterfall.querySelector<SVGRectElement>('rect[data-span-id="activity:act-w-cmd"]')!;
    expect(turnBar.getAttribute('x')).toBe('0');
    expect(turnBar.getAttribute('width')).toBe('240');
    expect(turnBar.getAttribute('class')).toContain('rtw-bar-llm');
    expect(readBar.getAttribute('x')).toBe('24');
    expect(readBar.getAttribute('width')).toBe('60');
    expect(readBar.getAttribute('class')).toContain('rtw-bar-tool');
    expect(cmdBar.getAttribute('x')).toBe('120');
    expect(cmdBar.getAttribute('width')).toBe('120');
    expect(cmdBar.getAttribute('class')).toContain('rtw-bar-error');

    // Run-level ToolCallGroupSummary is also available inside the 运行与控制 trace disclosure.
    const runSummary = screen.getByRole('region', { name: '本运行操作过程摘要' });
    expect(within(runSummary).getByText('已执行 2 项操作 · 读取 1 · 命令 1')).toBeVisible();
    expect(dialog.querySelectorAll('[style]')).toHaveLength(0);

    // Clicking an activity span switches back to 运行记录 tab.
    await user.click(within(waterfall).getByRole('button', { name: /读取 metrics\.json/ }));
    expect(screen.getByRole('tab', { name: '运行记录' })).toHaveAttribute('aria-selected', 'true');
    expect(dialog.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('does not fabricate RunTraceWaterfall spans when no factual timestamps are present', async () => {
    const scoped = {
      task_id: worker.task_id,
      run_id: worker.run_id,
      role: 'executor' as const,
      instance_id: worker.instance_id!,
    };
    const { api } = mockWorkerBackend(reply({
      rev: '2',
      turns: [turnView({ ...scoped, id: 'turn-no-ts', started_at_ms: null, ended_at_ms: null })],
      activities: [
        activity({ ...scoped, id: 'act-no-ts-1', turn_id: 'turn-no-ts', order: '1', started_at_ms: null, ended_at_ms: null, duration: null }),
        activity({ ...scoped, id: 'act-no-ts-2', turn_id: 'turn-no-ts', order: '2', started_at_ms: null, ended_at_ms: null, duration: null }),
      ],
    }));

    render(
      <WorkerDetail
        api={api}
        projectId="p"
        project={project()}
        connected
        worker={worker}
        instances={instances}
        onClose={vi.fn()}
        onFailure={vi.fn()}
      />,
    );

    const dialog = screen.getByRole('dialog');
    await screen.findByRole('region', { name: '分析实例本轮操作摘要' });
    fireEvent.click(screen.getByRole('tab', { name: '运行与控制' }));
    expect(await screen.findByRole('region', { name: '本运行操作过程摘要' })).toBeVisible();
    // No timestamps existed -> RunTraceWaterfall must NOT appear.
    expect(screen.queryByRole('region', { name: '运行耗时瀑布' })).not.toBeInTheDocument();
    expect(dialog.querySelector('.rtw-root')).toBeNull();
    expect(dialog.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('renders a truthful open span from run active_since_ms when no turn timestamps exist yet', async () => {
    const { api } = mockWorkerBackend(reply({
      rev: '2',
      runs: [{
        task_id: worker.task_id,
        run_id: worker.run_id!,
        instance_id: worker.instance_id!,
        turn_state: 'running',
        latest_activity: null,
        active_since_ms: T0 + 5000,
      }],
    }));

    render(
      <WorkerDetail
        api={api}
        projectId="p"
        project={project()}
        connected
        worker={{ ...worker, turn_state: 'running', exit: null }}
        instances={instances}
        onClose={vi.fn()}
        onFailure={vi.fn()}
      />,
    );

    const dialog = screen.getByRole('dialog');
    await waitFor(() => expect(api.feed).toHaveBeenCalled());
    fireEvent.click(screen.getByRole('tab', { name: '运行与控制' }));
    const waterfall = await screen.findByRole('region', { name: '运行耗时瀑布' });
    expect(within(waterfall).getByText('运行活跃期')).toBeVisible();
    expect(within(waterfall).getAllByText('进行中').length).toBeGreaterThanOrEqual(1);
    expect(waterfall.querySelector('rect[data-span-id="run:run-one"]')).not.toBeNull();
    expect(dialog.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('keeps WorkerDetail.tsx and TurnBlock.tsx strictly compliant with CSP and cascade rules', () => {
    for (const rel of ['WorkerDetail.tsx', 'transcript/TurnBlock.tsx']) {
      const source = readFileSync(sourceFile(rel), 'utf8');
      expect(source).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=\s*(?:\{|["'])/);
      expect(source).not.toMatch(/<style[\s>]/i);
      expect(source).not.toMatch(/\.style\.[A-Za-z_]/);
      expect(source).not.toMatch(/^\s*import\s+[^'"]*\.css['"]/m);
    }
  });
});
