import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ApiClient } from '../api';
import NativeQuotaRing, {
  extractWindowUsedPercent,
  formatQuotaResetLabel,
  selectQuotaSummary,
} from './NativeQuotaRing';
import NativeQuotaWindows from './NativeQuotaWindows';
import { quotaPercent } from './quotaFacts';
import type { NativeQuotaView, NativeQuotaWindow } from './quotaTypes';

const tsxFilePath = existsSync(resolve(process.cwd(), 'src/processes/NativeQuotaRing.tsx'))
  ? resolve(process.cwd(), 'src/processes/NativeQuotaRing.tsx')
  : resolve(process.cwd(), 'web/src/processes/NativeQuotaRing.tsx');
const windowsTsxFilePath = existsSync(resolve(process.cwd(), 'src/processes/NativeQuotaWindows.tsx'))
  ? resolve(process.cwd(), 'src/processes/NativeQuotaWindows.tsx')
  : resolve(process.cwd(), 'web/src/processes/NativeQuotaWindows.tsx');
const factsTsFilePath = existsSync(resolve(process.cwd(), 'src/processes/quotaFacts.ts'))
  ? resolve(process.cwd(), 'src/processes/quotaFacts.ts')
  : resolve(process.cwd(), 'web/src/processes/quotaFacts.ts');
const cssFilePath = existsSync(resolve(process.cwd(), 'src/processes/native-quota-ring.css'))
  ? resolve(process.cwd(), 'src/processes/native-quota-ring.css')
  : resolve(process.cwd(), 'web/src/processes/native-quota-ring.css');

function makeWindow(overrides: Partial<NativeQuotaWindow> = {}): NativeQuotaWindow {
  return {
    utilization: { value: '37', scale: 'percent' },
    duration_minutes: 300,
    reset_at_ms: Date.now() + (2 * 60 + 15) * 60_000 + 30_000,
    status: 'allowed',
    observed_at_ms: Date.now(),
    ...overrides,
  };
}

function makeQuotaView(overrides: Partial<NativeQuotaView> = {}): NativeQuotaView {
  const now = Date.now();
  return {
    project_id: 'proj-alpha',
    conversation_id: 'default',
    scope: { kind: 'coordinator' },
    coverage: 'reported_only',
    attempts: [
      {
        attempt_id: 'att-1',
        session_id: 'sess-1',
        instance_id: 'inst-claude',
        observation_current: true,
        evidence: {
          source: 'claude_rate_limit_event',
          incomplete: false,
          buckets: [
            {
              bucket_key: 'five_hour',
              bucket_id: 'five_hour',
              limit_name: null,
              model_alias: null,
              plan_type: 'max',
              primary: makeWindow({
                utilization: { value: '0.37', scale: 'fraction' },
                duration_minutes: 300,
                reset_at_ms: now + (2 * 60 + 15) * 60_000 + 25_000,
                status: 'allowed',
                observed_at_ms: now,
              }),
              secondary: null,
              credits: null,
              spend_control_reached: null,
              reached_type: null,
              overage: null,
              surpassed_threshold: null,
              observed_at_ms: now,
            },
            {
              bucket_key: 'seven_day',
              bucket_id: 'seven_day',
              limit_name: null,
              model_alias: null,
              plan_type: 'max',
              primary: makeWindow({
                utilization: { value: '61', scale: 'percent' },
                duration_minutes: 10080,
                reset_at_ms: now + (4 * 24 + 4) * 60 * 60_000 + 25_000,
                status: 'allowed',
                observed_at_ms: now,
              }),
              secondary: null,
              credits: null,
              spend_control_reached: null,
              reached_type: null,
              overage: {
                window: makeWindow({
                  utilization: { value: '12.5', scale: 'percent' },
                  duration_minutes: null,
                  reset_at_ms: now + 35_000,
                  status: 'allowed',
                  observed_at_ms: now,
                }),
                in_use: false,
                disabled_reason: null,
              },
              surpassed_threshold: null,
              observed_at_ms: now,
            },
          ],
        },
      },
    ],
    ...overrides,
  };
}

function createMockApi(
  impl?: (projectId: string, signal?: AbortSignal) => Promise<NativeQuotaView>,
  conversationId?: string,
) {
  const coordinatorNativeQuota = vi.fn(
    impl ?? (async () => makeQuotaView({ conversation_id: conversationId ?? 'default' })),
  );
  const api = {
    conversationId,
    coordinatorNativeQuota,
  } as unknown as ApiClient;
  return { api, coordinatorNativeQuota };
}

describe('NativeQuotaRing pure helpers', () => {
  it('formats Chinese reset countdown labels strictly from reset_at_ms', () => {
    const now = 1_700_000_000_000;
    expect(formatQuotaResetLabel(null, now)).toBeNull();
    expect(formatQuotaResetLabel(now - 5_000, now)).toBe('已到重置时间');
    expect(formatQuotaResetLabel(now + 25_000, now)).toBe('即将重置');
    expect(formatQuotaResetLabel(now + 18 * 60_000, now)).toBe('18 分钟后重置');
    expect(formatQuotaResetLabel(now + (2 * 60 + 15) * 60_000, now)).toBe('2 小时 15 分后重置');
    expect(formatQuotaResetLabel(now + 3 * 60 * 60_000, now)).toBe('3 小时后重置');
    expect(formatQuotaResetLabel(now + (4 * 24 + 4) * 60 * 60_000, now)).toBe('4 天 4 小时后重置');
    expect(formatQuotaResetLabel(now + 5 * 24 * 60 * 60_000, now)).toBe('5 天后重置');
  });

  it('extracts valid percentages cleanly and rejects empty/out-of-range values', () => {
    expect(quotaPercent('')).toBeNull();
    expect(quotaPercent('   ')).toBeNull();
    expect(quotaPercent('', 'fraction')).toBeNull();
    expect(quotaPercent('   ', 'fraction')).toBeNull();
    expect(quotaPercent('NaN')).toBeNull();
    expect(quotaPercent('Infinity')).toBeNull();
    expect(quotaPercent('-1')).toBeNull();
    expect(quotaPercent('101')).toBeNull();
    expect(quotaPercent('0')).toBe(0);
    expect(quotaPercent('0.425', 'fraction')).toBeCloseTo(42.5);
    expect(quotaPercent('75', 'percent')).toBe(75);
    expect(
      extractWindowUsedPercent(makeWindow({ utilization: { value: '', scale: 'percent' } })),
    ).toBeNull();
    expect(
      extractWindowUsedPercent(makeWindow({ utilization: { value: '0.425', scale: 'fraction' } })),
    ).toBeCloseTo(42.5);
    expect(
      extractWindowUsedPercent(makeWindow({ utilization: { value: '75', scale: 'percent' } })),
    ).toBe(75);
    expect(
      extractWindowUsedPercent(makeWindow({ utilization: { value: '  ', scale: 'percent' } })),
    ).toBeNull();
    expect(
      extractWindowUsedPercent(makeWindow({ utilization: { value: '120', scale: 'percent' } })),
    ).toBeNull();
    expect(
      extractWindowUsedPercent(makeWindow({ utilization: null })),
    ).toBeNull();
    expect(
      extractWindowUsedPercent({
        ...makeWindow({ utilization: null }),
        remaining_percent: 22,
      } as NativeQuotaWindow),
    ).toBe(78);
  });

  it('prioritizes current attempt and highest-pressure reported window', () => {
    const view = makeQuotaView();
    const summary = selectQuotaSummary(view);
    expect(summary).not.toBeNull();
    expect(summary?.headline.usedPercent).toBe(61);
    expect(summary?.headline.bucketKey).toBe('seven_day');
    expect(summary?.entries).toHaveLength(3);
  });
});

describe('NativeQuotaRing component', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('renders null with zero API calls when disconnected, hidden, or without projectId', () => {
    const { api, coordinatorNativeQuota } = createMockApi();

    const r1 = render(<NativeQuotaRing api={api} projectId="" connected />);
    expect(r1.container.firstChild).toBeNull();
    r1.unmount();

    const r2 = render(<NativeQuotaRing api={api} projectId="proj-alpha" connected={false} />);
    expect(r2.container.firstChild).toBeNull();
    r2.unmount();

    const r3 = render(<NativeQuotaRing api={api} projectId="proj-alpha" connected visible={false} />);
    expect(r3.container.firstChild).toBeNull();
    r3.unmount();

    expect(coordinatorNativeQuota).not.toHaveBeenCalled();
  });

  it('renders null when API reports empty attempts, null utilization, or fails silently', async () => {
    const emptyApi = createMockApi(async () =>
      makeQuotaView({
        attempts: [
          {
            attempt_id: 'att-empty',
            session_id: 'sess-1',
            instance_id: 'inst-1',
            observation_current: true,
            evidence: {
              source: 'codex_rate_limits',
              incomplete: false,
              buckets: [
                {
                  bucket_key: 'default',
                  bucket_id: 'default',
                  limit_name: null,
                  model_alias: null,
                  plan_type: null,
                  primary: makeWindow({ utilization: null, status: null, reset_at_ms: null }),
                  secondary: null,
                  credits: null,
                  spend_control_reached: null,
                  reached_type: null,
                  overage: null,
                  surpassed_threshold: null,
                  observed_at_ms: null,
                },
              ],
            },
          },
        ],
      }),
    );

    const { container, rerender } = render(
      <NativeQuotaRing api={emptyApi.api} projectId="proj-alpha" connected />,
    );
    await waitFor(() => expect(emptyApi.coordinatorNativeQuota).toHaveBeenCalledTimes(1));
    expect(container.firstChild).toBeNull();

    const failingApi = createMockApi(async () => {
      throw new Error('503 temporary failure');
    });
    rerender(<NativeQuotaRing api={failingApi.api} projectId="proj-alpha" connected />);
    await waitFor(() => expect(failingApi.coordinatorNativeQuota).toHaveBeenCalledTimes(1));
    expect(container.firstChild).toBeNull();
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('renders CSP-safe circular SVG progress ring and opens factual breakdown popover on hover and click', async () => {
    const user = userEvent.setup();
    const { api, coordinatorNativeQuota } = createMockApi();

    const { container } = render(
      <NativeQuotaRing api={api} projectId="proj-alpha" connected placement="sidebar" />,
    );

    const trigger = await screen.findByRole('button', { name: /Claude Code 原生额度/ });
    expect(coordinatorNativeQuota).toHaveBeenCalledTimes(1);
    expect(coordinatorNativeQuota).toHaveBeenCalledWith('proj-alpha', expect.any(AbortSignal));

    // Strict CSP: zero inline style attributes anywhere in rendered DOM.
    expect(container.querySelector('[style]')).toBeNull();
    expect(container.querySelector('style')).toBeNull();

    // SVG circle uses pathLength=100 & strokeDasharray="${pct} 100" without inline style.
    const fillCircle = container.querySelector('.native-quota-ring-fill');
    expect(fillCircle).not.toBeNull();
    expect(fillCircle?.getAttribute('pathLength')).toBe('100');
    expect(fillCircle?.getAttribute('stroke-dasharray')).toBe('61 100');
    expect(trigger.getAttribute('data-warn')).toBeNull();

    // Hover opens preview tooltip with all reported buckets/windows and footnote.
    fireEvent.mouseEnter(container.querySelector('.native-quota-ring-wrap')!);
    const preview = await screen.findByRole('tooltip', { name: /Claude Code 原生已报告额度明细/ });
    expect(preview).toHaveTextContent('MAX');
    expect(preview).toHaveTextContent('5 小时窗口');
    expect(preview).toHaveTextContent('37%');
    expect(preview).toHaveTextContent('2 小时 15 分后重置');
    expect(preview).toHaveTextContent('7 天窗口');
    expect(preview).toHaveTextContent('61%');
    expect(preview).toHaveTextContent('4 天 4 小时后重置');
    expect(preview).toHaveTextContent('7 天窗口 · 额外用量');
    expect(preview).toHaveTextContent('12.5%');
    expect(preview).toHaveTextContent('即将重置');
    expect(preview).toHaveTextContent('原生允许');
    expect(preview).toHaveTextContent('仅显示原生已报告额度事实');
    // Freshness is the actual observation time, not something implied by a live-looking countdown.
    expect(preview).toHaveTextContent('原生观测于 ');
    expect(container.querySelector('[style]')).toBeNull();

    // Click pins dialog; Escape closes and restores focus to trigger.
    await user.click(trigger);
    expect(screen.getByRole('dialog', { name: /Claude Code 原生已报告额度明细/ })).toBeInTheDocument();
    expect(trigger).toHaveAttribute('aria-expanded', 'true');

    fireEvent.keyDown(document, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(document.activeElement).toBe(trigger);

    // Click again to pin, then pointerdown outside closes it.
    await user.click(trigger);
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    fireEvent.pointerDown(document.body);
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('sets data-warn="mid" at >=75% / allowed_warning and data-warn="high" at >=90% / rejected', async () => {
    const midView = makeQuotaView({
      attempts: [
        {
          attempt_id: 'att-mid',
          session_id: 'sess-mid',
          instance_id: 'inst-codex',
          observation_current: true,
          evidence: {
            source: 'codex_rate_limits',
            incomplete: false,
            buckets: [
              {
                bucket_key: 'codex',
                bucket_id: 'codex',
                limit_name: null,
                model_alias: null,
                plan_type: 'pro',
                primary: makeWindow({
                  utilization: { value: '78', scale: 'percent' },
                  duration_minutes: 300,
                  status: 'allowed_warning',
                }),
                secondary: makeWindow({
                  utilization: { value: '40', scale: 'percent' },
                  duration_minutes: 10080,
                  status: 'allowed',
                }),
                credits: null,
                spend_control_reached: null,
                reached_type: null,
                overage: null,
                surpassed_threshold: null,
                observed_at_ms: Date.now(),
              },
            ],
          },
        },
      ],
    });

    const highView = makeQuotaView({
      attempts: [
        {
          attempt_id: 'att-high',
          session_id: 'sess-high',
          instance_id: 'inst-codex',
          observation_current: true,
          evidence: {
            source: 'codex_rate_limits',
            incomplete: false,
            buckets: [
              {
                bucket_key: 'codex',
                bucket_id: 'codex',
                limit_name: null,
                model_alias: null,
                plan_type: 'pro',
                primary: makeWindow({
                  utilization: { value: '96', scale: 'percent' },
                  duration_minutes: 300,
                  status: 'rejected',
                }),
                secondary: null,
                credits: null,
                spend_control_reached: null,
                reached_type: null,
                overage: null,
                surpassed_threshold: null,
                observed_at_ms: Date.now(),
              },
            ],
          },
        },
      ],
    });

    let currentPayload = midView;
    const { api } = createMockApi(async () => currentPayload);
    const { rerender } = render(
      <NativeQuotaRing api={api} projectId="proj-alpha" connected refreshKey="v1" placement="inline" />,
    );

    const midBtn = await screen.findByRole('button', { name: /Codex 原生额度/ });
    expect(midBtn).toHaveAttribute('data-warn', 'mid');
    expect(midBtn).toHaveAttribute('data-placement', 'inline');

    fireEvent.click(midBtn);
    expect(screen.getByText('额度警告')).toBeInTheDocument();
    expect(screen.getByText('主窗口 · 5 小时')).toBeInTheDocument();
    expect(screen.getByText('次窗口 · 7 天')).toBeInTheDocument();

    currentPayload = highView;
    rerender(
      <NativeQuotaRing api={api} projectId="proj-alpha" connected refreshKey="v2" placement="inline" />,
    );

    await waitFor(() => {
      expect(screen.getByRole('button', { name: /96%/ })).toHaveAttribute('data-warn', 'high');
    });
    // Popover stays open across in-place refreshKey updates and refreshes to the new native status.
    expect(screen.getByText('原生拒绝')).toBeInTheDocument();

    // Clicking the trigger again unpins and closes the popover.
    fireEvent.click(screen.getByRole('button', { name: /96%/ }));
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('clears the previous project ring immediately when switching projects or disconnecting', async () => {
    let resolveSecond!: (value: NativeQuotaView) => void;
    const secondPromise = new Promise<NativeQuotaView>(resolve => {
      resolveSecond = resolve;
    });
    const { api } = createMockApi(projectId =>
      projectId === 'proj-alpha' ? Promise.resolve(makeQuotaView({ project_id: 'proj-alpha' })) : secondPromise,
    );

    const { container, rerender } = render(
      <NativeQuotaRing api={api} projectId="proj-alpha" connected />,
    );
    await screen.findByRole('button', { name: /Claude Code 原生额度/ });

    // Switch to proj-beta while its response is still pending -> stale proj-alpha ring vanishes immediately.
    rerender(<NativeQuotaRing api={api} projectId="proj-beta" connected />);
    expect(container.firstChild).toBeNull();

    // Resolve proj-beta -> renders proj-beta ring, then disconnect -> renders null immediately.
    await act(async () => {
      resolveSecond(makeQuotaView({ project_id: 'proj-beta' }));
    });
    await screen.findByRole('button', { name: /Claude Code 原生额度/ });

    rerender(<NativeQuotaRing api={api} projectId="proj-beta" connected={false} />);
    expect(container.firstChild).toBeNull();
  });

  it('aborts in-flight requests on unmount and never polls on an interval', async () => {
    vi.useFakeTimers();
    let capturedSignal: AbortSignal | undefined;
    const { api, coordinatorNativeQuota } = createMockApi(
      (_projectId, signal) =>
        new Promise<NativeQuotaView>(resolve => {
          capturedSignal = signal;
          // Resolve immediately on microtask when not aborted.
          queueMicrotask(() => resolve(makeQuotaView()));
        }),
    );

    const { unmount } = render(<NativeQuotaRing api={api} projectId="proj-alpha" connected />);
    expect(coordinatorNativeQuota).toHaveBeenCalledTimes(1);
    expect(capturedSignal?.aborted).toBe(false);

    // Advance 2 minutes — zero interval polling should occur.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120_000);
    });
    expect(coordinatorNativeQuota).toHaveBeenCalledTimes(1);

    unmount();
    expect(capturedSignal?.aborted).toBe(true);
  });

  it('ticks the local countdown only while the popover is open, with no extra quota fetch, and clears the tick on close', async () => {
    const base = Date.UTC(2026, 10, 26, 4, 0, 0);
    vi.useFakeTimers();
    vi.setSystemTime(base);
    const setIntervalSpy = vi.spyOn(window, 'setInterval');
    const clearIntervalSpy = vi.spyOn(window, 'clearInterval');

    const { api, coordinatorNativeQuota } = createMockApi();
    const { container } = render(<NativeQuotaRing api={api} projectId="proj-alpha" connected />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const trigger = screen.getByRole('button', { name: /Claude Code 原生额度/ });
    expect(coordinatorNativeQuota).toHaveBeenCalledTimes(1);
    const countdownTicks = () => setIntervalSpy.mock.calls.filter(call => call[1] === 30_000);
    expect(countdownTicks()).toHaveLength(0);

    fireEvent.mouseEnter(container.querySelector('.native-quota-ring-wrap')!);
    expect(screen.getByRole('tooltip')).toHaveTextContent('2 小时 15 分后重置');
    expect(countdownTicks()).toHaveLength(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(screen.getByRole('tooltip')).toHaveTextContent('2 小时 14 分后重置');
    expect(coordinatorNativeQuota).toHaveBeenCalledTimes(1);

    // Closing the popover clears the local tick: no re-arm, no refetch, no further countdown work.
    const tickIndex = setIntervalSpy.mock.calls.findIndex(call => call[1] === 30_000);
    const armedTick = setIntervalSpy.mock.results[tickIndex]?.value;
    fireEvent.pointerDown(document.body);
    await act(async () => {});
    expect(screen.queryByRole('tooltip')).toBeNull();
    expect(clearIntervalSpy.mock.calls.some(call => call[0] === armedTick)).toBe(true);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(120_000);
    });
    expect(countdownTicks()).toHaveLength(1);
    expect(coordinatorNativeQuota).toHaveBeenCalledTimes(1);
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });

  it('scopes fetches via api.forConversation when conversationId is non-default and ignores stale default responses', async () => {
    const rootQuota = vi.fn(async () => makeQuotaView({ conversation_id: 'default' }));
    const scopedQuota = vi.fn<
      (projectId: string, signal?: AbortSignal) => Promise<NativeQuotaView>
    >();

    // First call returns a stale default-conversation payload -> must be ignored.
    scopedQuota.mockResolvedValueOnce(makeQuotaView({ conversation_id: 'default' }));
    // Second call returns the matching conversation-2 payload -> must be accepted.
    scopedQuota.mockResolvedValueOnce(
      makeQuotaView({
        conversation_id: 'conversation-2',
        attempts: [
          {
            attempt_id: 'att-conv-2',
            session_id: 'sess-conv-2',
            instance_id: 'inst-codex',
            observation_current: true,
            evidence: {
              source: 'codex_rate_limits',
              incomplete: false,
              buckets: [
                {
                  bucket_key: 'codex',
                  bucket_id: 'codex',
                  limit_name: null,
                  model_alias: null,
                  plan_type: 'pro',
                  primary: makeWindow({
                    utilization: { value: '52', scale: 'percent' },
                    duration_minutes: 300,
                    status: 'allowed',
                  }),
                  secondary: null,
                  credits: null,
                  spend_control_reached: null,
                  reached_type: null,
                  overage: null,
                  surpassed_threshold: null,
                  observed_at_ms: Date.now(),
                },
              ],
            },
          },
        ],
      }),
    );

    const forConversation = vi.fn((_projectId: string, conversationId: string) => ({
      conversationId,
      coordinatorNativeQuota: scopedQuota,
    }));

    const rootApi = {
      coordinatorNativeQuota: rootQuota,
      forConversation,
    } as unknown as ApiClient;

    const { container, rerender } = render(
      <NativeQuotaRing
        api={rootApi}
        projectId="proj-alpha"
        conversationId="conversation-2"
        connected
        refreshKey="stale-check"
      />,
    );

    await waitFor(() => expect(scopedQuota).toHaveBeenCalledTimes(1));
    expect(forConversation).toHaveBeenCalledWith('proj-alpha', 'conversation-2');
    expect(rootQuota).not.toHaveBeenCalled();
    // Stale response for 'default' must be rejected when expecting 'conversation-2'.
    expect(container.firstChild).toBeNull();

    // Refresh with a valid 'conversation-2' payload -> accepted and rendered.
    rerender(
      <NativeQuotaRing
        api={rootApi}
        projectId="proj-alpha"
        conversationId="conversation-2"
        connected
        refreshKey="matching-check"
      />,
    );

    const btn = await screen.findByRole('button', { name: /Codex 原生额度.*52%/ });
    expect(btn).toBeInTheDocument();
    expect(forConversation).toHaveBeenCalledTimes(1);
    expect(rootQuota).not.toHaveBeenCalled();

    // Switching back to 'default' clears the conversation-2 ring immediately and queries root api directly.
    rerender(
      <NativeQuotaRing
        api={rootApi}
        projectId="proj-alpha"
        conversationId="default"
        connected
        refreshKey="default-check"
      />,
    );
    expect(container.firstChild).toBeNull();
    await screen.findByRole('button', { name: /Claude Code 原生额度.*61%/ });
    expect(rootQuota).toHaveBeenCalledTimes(1);
    expect(forConversation).toHaveBeenCalledTimes(1);
  });

  it('reports empty or whitespace-only utilization as 尚未报告 instead of 0% in NativeQuotaWindows', async () => {
    const emptyUtilView = makeQuotaView({
      attempts: [
        {
          attempt_id: 'att-blank',
          session_id: 'sess-blank',
          instance_id: 'inst-claude',
          observation_current: true,
          evidence: {
            source: 'claude_rate_limit_event',
            incomplete: false,
            buckets: [
              {
                bucket_key: 'five_hour',
                bucket_id: 'five_hour',
                limit_name: null,
                model_alias: null,
                plan_type: 'max',
                primary: makeWindow({
                  utilization: { value: '', scale: 'percent' },
                  status: 'allowed',
                }),
                secondary: makeWindow({
                  utilization: { value: '   ', scale: 'fraction' },
                  status: 'allowed',
                }),
                credits: null,
                spend_control_reached: null,
                reached_type: null,
                overage: null,
                surpassed_threshold: null,
                observed_at_ms: Date.now(),
              },
            ],
          },
        },
      ],
    });
    const { api } = createMockApi(async () => emptyUtilView);

    const { container } = render(
      <NativeQuotaWindows
        api={api}
        projectId="proj-alpha"
        scope={{ kind: 'coordinator' }}
        connected
      />,
    );

    const labels = await screen.findAllByText('已用 尚未报告');
    expect(labels).toHaveLength(2);
    expect(screen.queryByText(/已用 0%/)).toBeNull();
    expect(container.querySelector('[role="meter"]')).toBeNull();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('enforces strict CSP source hygiene (zero inline style= or <style> tags)', () => {
    const tsx = readFileSync(tsxFilePath, 'utf8');
    const windowsTsx = readFileSync(windowsTsxFilePath, 'utf8');
    const factsTs = readFileSync(factsTsFilePath, 'utf8');
    const css = readFileSync(cssFilePath, 'utf8');
    for (const source of [tsx, windowsTsx, factsTs]) {
      expect(source).not.toMatch(/style=\{\{/);
      expect(source).not.toMatch(/\bstyle=\{/);
      expect(source).not.toMatch(/<style[\s>]/i);
    }
    expect(css).toContain('.native-quota-ring-fill');
    expect(css).toContain(":root[data-theme='dark']");
  });
});
