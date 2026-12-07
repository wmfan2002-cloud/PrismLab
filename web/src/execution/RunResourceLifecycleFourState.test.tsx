import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import ResourceRoutingMessage, { resourceRoutingMessage } from '../chat/ResourceRoutingMessage';
import type { Message } from '../chat/types';
import RunResourceLifecycle, { formatWorkerResourceSummary } from './RunResourceLifecycle';
import type { RunResourceRoutingView, WorkerResourceSummary } from './types';

afterEach(() => {
  cleanup();
});

type FourStateResourceInput = {
  id: string;
  kind: 'skill' | 'mcp';
  name: string;
  version?: string | null;
  source?: 'builtin' | 'saved' | null;
  reason?: string;
  status: 'injected' | 'deferred' | 'failed' | 'selected' | 'skipped';
  detail?: string | null;
  selection_feasible?: boolean | null;
  on_demand_available?: boolean | null;
  body_delivered?: boolean | null;
  mcp_bridge_provided?: boolean | null;
  content_digest?: string | null;
  content_bytes?: number | null;
  actual_use?: FourStateUsageInput[];
};

type FourStateUsageInput = {
  resource_id: string;
  kind: 'skill' | 'mcp';
  tool_name: string;
  status: 'running' | 'succeeded' | 'failed' | 'awaiting_approval' | 'denied';
  calls: number;
  detail?: string | null;
  selected_initially?: boolean;
  operation?: 'lab_skill' | 'lab_mcp_tools' | 'lab_mcp_call';
  execution_state?:
    | 'awaiting_approval'
    | 'approved'
    | 'claimed'
    | 'running'
    | 'succeeded'
    | 'failed'
    | 'denied'
    | 'cancelled'
    | 'outcome_unknown';
  succeeded_calls?: number | null;
};

type FourStateRoutingInput = {
  mode?: 'automatic' | 'manual' | 'none';
  selection_method?: 'local_match' | 'explicit' | 'none' | null;
  selected_at_ms?: number | null;
  revision?: number;
  delivery?: 'queued' | 'writing' | 'accepted' | 'processed' | 'failed' | 'reconcile' | null;
  notice?: string | null;
  executor_capabilities?: { lab_mcp: boolean; lab_skill: boolean } | null;
  bridge_attempt_id?: string | null;
  resources?: FourStateResourceInput[];
  usage?: FourStateUsageInput[];
};

function makeRouting(overrides: FourStateRoutingInput = {}): RunResourceRoutingView {
  const payload = {
    mode: overrides.mode ?? 'automatic',
    selection_method: overrides.selection_method ?? 'local_match',
    selected_at_ms: overrides.selected_at_ms ?? 1792500000000,
    revision: overrides.revision ?? 1,
    delivery: overrides.delivery ?? 'processed',
    notice: overrides.notice ?? null,
    executor_capabilities: overrides.executor_capabilities ?? { lab_mcp: true, lab_skill: true },
    bridge_attempt_id: overrides.bridge_attempt_id ?? 'attempt-1',
    resources: (overrides.resources ?? []).map(item => ({
      version: null,
      source: 'builtin',
      reason: '匹配任务需求',
      detail: null,
      ...item,
    })),
    usage: (overrides.usage ?? []).map(item => ({
      detail: null,
      selected_initially: true,
      ...item,
    })),
  };
  return payload as unknown as RunResourceRoutingView;
}

function makeWorkerSummary(
  overrides: Partial<WorkerResourceSummary> & {
    body_delivered_count?: number;
    mcp_bridge_provided_count?: number;
    skipped_count?: number;
    mcp_succeeded_count?: number;
  } = {},
): WorkerResourceSummary {
  const payload = {
    mode: 'automatic',
    skill_count: 0,
    injected_count: 0,
    deferred_count: 0,
    failed_count: 0,
    mcp_count: 0,
    mcp_used_count: 0,
    skill_read_count: 0,
    has_notice: false,
    ...overrides,
  };
  return payload as unknown as WorkerResourceSummary;
}

function makeRoutingChatMessage(payload: Record<string, unknown>, overrides: Partial<Message> = {}): Message {
  return {
    id: 'msg-routing-1',
    sequence: '10',
    author: 'lab',
    instance_id: null,
    task_id: 'task-1',
    run_id: 'run-1',
    kind: 'status',
    text: JSON.stringify(payload),
    delivery: 'processed',
    delivery_applicable: true,
    recipient: 'claude-one',
    turn_id: null,
    ...overrides,
  };
}

describe('RunResourceLifecycle four-state rendering', () => {
  it('renders the four-dimension overview and per-resource cells accurately', () => {
    const routing = makeRouting({
      resources: [
        {
          id: 'skill-lit',
          kind: 'skill',
          name: 'literature-review',
          status: 'injected',
          selection_feasible: true,
          body_delivered: true,
          content_bytes: 2048,
          content_digest: 'abcdef1234567890fedcba',
        },
        {
          id: 'mcp-arxiv',
          kind: 'mcp',
          name: 'arxiv-search',
          status: 'selected',
          selection_feasible: true,
          mcp_bridge_provided: true,
        },
      ],
      usage: [
        {
          resource_id: 'mcp-arxiv',
          kind: 'mcp',
          tool_name: 'search_papers',
          operation: 'lab_mcp_call',
          status: 'succeeded',
          execution_state: 'succeeded',
          calls: 2,
          succeeded_calls: 2,
        },
      ],
    });

    render(<RunResourceLifecycle routing={routing} finished />);

    const overview = screen.getByRole('list', { name: '资源四态总览' });
    const cells = within(overview).getAllByRole('listitem');
    expect(cells.map(cell => cell.textContent)).toEqual([
      '选择可行2 项可行',
      '正文已送达1/1 已送达',
      'MCP 桥已提供1/1 已提供',
      '实际调用已调用 ×2',
    ]);

    expect(screen.getByText('1 Skill（1 已送达） · 1 MCP · 实际调用 1 项')).toBeVisible();

    const skillDims = screen.getByLabelText('literature-review 四态明细');
    expect(skillDims).toHaveTextContent('选择可行可行');
    expect(skillDims).toHaveTextContent('正文已送达已送达 (2.0 KB)');
    expect(skillDims).toHaveTextContent('MCP 桥已提供已内联无需桥');

    const mcpDims = screen.getByLabelText('arxiv-search 四态明细');
    expect(mcpDims).toHaveTextContent('选择可行可行');
    expect(mcpDims).toHaveTextContent('正文已送达仅服务入口');
    expect(mcpDims).toHaveTextContent('MCP 桥已提供已提供（未预连接）');
    expect(mcpDims).toHaveTextContent('实际调用已调用 ×2');
  });

  it('displays 无桥跳过 for skipped MCP, excludes it from active MCP count, and shows bridge capability notice', () => {
    const routing = makeRouting({
      executor_capabilities: { lab_mcp: false, lab_skill: false },
      resources: [
        {
          id: 'skill-inline',
          kind: 'skill',
          name: 'inline-guide',
          status: 'injected',
          selection_feasible: true,
          body_delivered: true,
          content_bytes: 512,
        },
        {
          id: 'mcp-blocked',
          kind: 'mcp',
          name: 'blocked-mcp',
          status: 'skipped',
          selection_feasible: false,
          on_demand_available: false,
          mcp_bridge_provided: false,
        },
      ],
    });

    render(<RunResourceLifecycle routing={routing} />);

    // Skipped MCP is excluded from active MCP count in header summary (no "1 MCP").
    expect(screen.getByText('1 Skill（1 已送达） · 1 项无桥跳过')).toBeVisible();
    expect(screen.getByText('无桥跳过')).toBeVisible();
    expect(
      screen.getByText('当前执行器无 Lab 工具桥：已跳过 MCP，延期 Skill 无 lab_skill 按需读取通道（完整内联 Skill 正文仍可送达）。'),
    ).toBeVisible();

    const overview = screen.getByRole('list', { name: '资源四态总览' });
    expect(overview).toHaveTextContent('选择可行1/2 可行');
    expect(overview).toHaveTextContent('MCP 桥已提供无桥 · 跳过 1');

    const mcpDims = screen.getByLabelText('blocked-mcp 四态明细');
    expect(mcpDims).toHaveTextContent('选择可行已跳过（无桥）');
    expect(mcpDims).toHaveTextContent('MCP 桥已提供无 Lab 桥');
  });

  it('shows 已选择 · 桥提供待确认 when selected MCP has mcp_bridge_provided: null', () => {
    const routing = makeRouting({
      bridge_attempt_id: null,
      resources: [
        {
          id: 'mcp-pending-bridge',
          kind: 'mcp',
          name: 'pending-bridge-mcp',
          status: 'selected',
          selection_feasible: true,
          mcp_bridge_provided: null,
        },
      ],
    });

    render(<RunResourceLifecycle routing={routing} />);

    expect(screen.getByText('已选择 · 桥提供待确认')).toBeVisible();
    expect(screen.queryByText('已提供入口（按需连接）')).not.toBeInTheDocument();

    const overview = screen.getByRole('list', { name: '资源四态总览' });
    expect(overview).toHaveTextContent('MCP 桥已提供待确认');

    const mcpDims = screen.getByLabelText('pending-bridge-mcp 四态明细');
    expect(mcpDims).toHaveTextContent('MCP 桥已提供待确认');
  });

  it('distinguishes lab_mcp_tools discovery from lab_mcp_call and does not count Fine approved/awaiting_approval as succeeded', () => {
    const discoveryOnly = makeRouting({
      resources: [
        {
          id: 'mcp-docs',
          kind: 'mcp',
          name: 'docs-mcp',
          status: 'selected',
          selection_feasible: true,
          mcp_bridge_provided: true,
        },
      ],
      usage: [
        {
          resource_id: 'mcp-docs',
          kind: 'mcp',
          tool_name: 'lab_mcp_tools',
          operation: 'lab_mcp_tools',
          status: 'succeeded',
          execution_state: 'succeeded',
          calls: 1,
          succeeded_calls: 1,
        },
      ],
    });

    const { rerender } = render(<RunResourceLifecycle routing={discoveryOnly} finished />);
    expect(screen.getByText('工具发现')).toBeVisible();
    expect(screen.getAllByText('查看工具列表').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('· 已查列表')).toBeVisible();
    expect(screen.getByRole('list', { name: '资源四态总览' })).toHaveTextContent('实际调用仅查列表 ×1');
    expect(screen.getByText('1 MCP · 使用记录 1 条')).toBeVisible();
    expect(screen.queryByText(/实际调用 \d+ 项/)).not.toBeInTheDocument();

    const fineAwaiting = makeRouting({
      resources: [
        {
          id: 'mcp-docs',
          kind: 'mcp',
          name: 'docs-mcp',
          status: 'selected',
          selection_feasible: true,
          mcp_bridge_provided: true,
        },
      ],
      usage: [
        {
          resource_id: 'mcp-docs',
          kind: 'mcp',
          tool_name: 'fetch_doc',
          operation: 'lab_mcp_call',
          status: 'awaiting_approval',
          execution_state: 'awaiting_approval',
          calls: 1,
          succeeded_calls: 0,
        },
      ],
    });

    rerender(<RunResourceLifecycle routing={fineAwaiting} />);
    expect(screen.getByText('· 待批准')).toBeVisible();
    expect(screen.getByRole('list', { name: '资源四态总览' })).toHaveTextContent('实际调用待批准');
    expect(screen.getByText('1 MCP · 有待确认调用')).toBeVisible();
    expect(screen.queryByText(/已调用/)).not.toBeInTheDocument();

    const fineApproved = makeRouting({
      resources: [
        {
          id: 'mcp-docs',
          kind: 'mcp',
          name: 'docs-mcp',
          status: 'selected',
          selection_feasible: true,
          mcp_bridge_provided: true,
        },
      ],
      usage: [
        {
          resource_id: 'mcp-docs',
          kind: 'mcp',
          tool_name: 'fetch_doc',
          operation: 'lab_mcp_call',
          status: 'awaiting_approval',
          execution_state: 'approved',
          calls: 1,
          succeeded_calls: 0,
        },
      ],
    });

    rerender(<RunResourceLifecycle routing={fineApproved} />);
    expect(screen.getByText('· 已批准待领取')).toBeVisible();
    expect(screen.getByRole('list', { name: '资源四态总览' })).toHaveTextContent('实际调用已批准待领取');
    expect(screen.getByText('1 MCP · 有待确认调用')).toBeVisible();
    expect(screen.queryByText(/已调用/)).not.toBeInTheDocument();
  });
});

describe('formatWorkerResourceSummary with four-state counts', () => {
  it('excludes skipped MCPs from active MCP count and shows skipped warning', () => {
    const formatted = formatWorkerResourceSummary(
      makeWorkerSummary({
        skill_count: 1,
        injected_count: 1,
        body_delivered_count: 1,
        mcp_count: 0,
        skipped_count: 2,
      }),
    );

    expect(formatted).not.toBeNull();
    expect(formatted!.warning).toBe(true);
    expect(formatted!.text).toBe('资源：1 Skill（1 已送达） · 无桥跳过 2');
    expect(formatted!.title).toContain('正文已送达 1');
    expect(formatted!.title).toContain('无桥跳过 2 项');
  });

  it('uses mcp_succeeded_count instead of mcp_used_count so awaiting/discovery does not claim invocation', () => {
    const pendingOrDiscovery = formatWorkerResourceSummary(
      makeWorkerSummary({
        mcp_count: 1,
        mcp_bridge_provided_count: 1,
        mcp_used_count: 1,
        mcp_succeeded_count: 0,
      }),
    );
    expect(pendingOrDiscovery!.text).toBe('资源：1 MCP（桥 1）');
    expect(pendingOrDiscovery!.text).not.toContain('已调用');

    const succeeded = formatWorkerResourceSummary(
      makeWorkerSummary({
        mcp_count: 1,
        mcp_bridge_provided_count: 1,
        mcp_used_count: 1,
        mcp_succeeded_count: 1,
      }),
    );
    expect(succeeded!.text).toBe('资源：1 MCP（桥 1，已调用 1）');
  });
});

describe('resourceRoutingMessage W10-C1 schema parsing', () => {
  it('accepts W10-C1 four-state fields and renders capability notice + skipped MCP status', () => {
    const message = makeRoutingChatMessage({
      kind: 'resource_routing',
      version: 1,
      task_id: 'task-1',
      run_id: 'run-1',
      instance_id: 'claude-one',
      revision: 2,
      mode: 'automatic',
      selection_method: 'local_match',
      selected_at_ms: 1792500000000,
      notice: null,
      executor_capabilities: { lab_mcp: false, lab_skill: true },
      resources: [
        {
          id: 'skill-1',
          kind: 'skill',
          name: 'research-methods',
          version: '1.0.0',
          source: 'builtin',
          reason: '需要检索规范',
          status: 'injected',
          detail: null,
          selection_feasible: true,
          on_demand_available: true,
          content_digest: 'a'.repeat(64),
          content_bytes: 1536,
        },
        {
          id: 'mcp-1',
          kind: 'mcp',
          name: 'search-service',
          version: null,
          source: 'saved',
          reason: '检索论文',
          status: 'skipped',
          detail: '执行器无 Lab MCP 桥',
          selection_feasible: false,
          on_demand_available: false,
          content_digest: null,
          content_bytes: null,
        },
      ],
      injections: [
        {
          id: 'skill-1',
          name: 'research-methods',
          version: '1.0.0',
          reason: '需要检索规范',
          body: '# Full SKILL.md body',
          content_digest: 'a'.repeat(64),
          content_bytes: 1536,
        },
      ],
    });

    const parsed = resourceRoutingMessage(message);
    expect(parsed).not.toBeNull();
    expect(parsed!.executorCapabilities).toEqual({ lab_mcp: false, lab_skill: true });
    expect(parsed!.resources[0]).toMatchObject({
      id: 'skill-1',
      selectionFeasible: true,
      onDemandAvailable: true,
      contentDigest: 'a'.repeat(64),
      contentBytes: 1536,
    });
    expect(parsed!.resources[1]).toMatchObject({
      id: 'mcp-1',
      status: 'skipped',
      selectionFeasible: false,
      onDemandAvailable: false,
    });

    render(<ResourceRoutingMessage messageId={message.id} value={parsed!} recipientLabel="审查实例" />);
    expect(screen.getByText('当前执行器无 Lab MCP 桥：已跳过 MCP，无法调用按需 MCP。')).toBeVisible();
    fireEvent.click(screen.getByText('查看资源 · r2'));
    expect(screen.getByText('已跳过 · 执行器无 Lab MCP 桥')).toBeVisible();
  });

  it('still rejects unknown fields on top-level, executor_capabilities, resources, and injections', () => {
    const basePayload = {
      kind: 'resource_routing',
      version: 1,
      task_id: 'task-1',
      run_id: 'run-1',
      instance_id: 'claude-one',
      revision: 1,
      mode: 'automatic',
      notice: null,
      executor_capabilities: { lab_mcp: true, lab_skill: true },
      resources: [
        {
          id: 'skill-1',
          kind: 'skill',
          name: 'research-methods',
          version: null,
          source: 'builtin',
          reason: '匹配',
          status: 'injected',
          detail: null,
          selection_feasible: true,
          on_demand_available: true,
          content_digest: 'b'.repeat(64),
          content_bytes: 100,
        },
      ],
      injections: [
        {
          id: 'skill-1',
          name: 'research-methods',
          version: null,
          reason: '匹配',
          body: '# SKILL.md',
          content_digest: 'b'.repeat(64),
          content_bytes: 100,
        },
      ],
    };

    expect(resourceRoutingMessage(makeRoutingChatMessage({ ...basePayload, unknown_top: true }))).toBeNull();

    expect(
      resourceRoutingMessage(
        makeRoutingChatMessage({
          ...basePayload,
          executor_capabilities: { lab_mcp: true, lab_skill: true, extra_cap: false },
        }),
      ),
    ).toBeNull();

    expect(
      resourceRoutingMessage(
        makeRoutingChatMessage({
          ...basePayload,
          resources: [{ ...basePayload.resources[0], unknown_resource_field: 'nope' }],
        }),
      ),
    ).toBeNull();

    expect(
      resourceRoutingMessage(
        makeRoutingChatMessage({
          ...basePayload,
          injections: [{ ...basePayload.injections[0], unknown_injection_field: 'nope' }],
        }),
      ),
    ).toBeNull();

    expect(
      resourceRoutingMessage(
        makeRoutingChatMessage({
          ...basePayload,
          resources: [{ ...basePayload.resources[0], content_bytes: -5 }],
        }),
      ),
    ).toBeNull();
  });
});
