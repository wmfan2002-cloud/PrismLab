import { describe, expect, it } from 'vitest';
import type { TurnUsage } from '../feed/types';
import type { Message } from '../types';
import { activityStatus, activityStatusHelp, isHiddenInternalRecoveryNoise, sessionModelHint, turnEffortSummary, turnEffortText, turnErrorSource, turnErrorSummary, turnErrorTitle, turnModelText, usageText } from './presentation';

const usage = (overrides: Partial<TurnUsage> = {}): TurnUsage => ({ source: 'upstream', scope: null, input_includes_cache: null, input_tokens: 1200, output_tokens: 300, cost_usd: null, ...overrides });

it('distinguishes an estimated turn cost from a native bill and keeps absent estimates unknown', () => {
  expect(usageText(usage({ scope: 'turn_total', cost_source: 'estimated', estimated_cost_usd: '0.000000001' }))).toContain('本轮费用估算 $0.000000001（非原生费用报告）');
  expect(usageText(usage({ cost_source: 'estimated' }))).toContain('费用估算 未知');
  expect(usageText(usage({ cost_source: 'unknown', cost_usd: null }))).toContain('费用未知');
});

describe('usage text', () => {
  it.each<[TurnUsage['scope'], string]>([
    ['turn_total', '本轮合计 · '], ['last_request', '最后一次请求 · '], ['last_message', '最后一条消息 · '],
  ])('names the %s window before the numbers', (scope, prefix) => {
    expect(usageText(usage({ scope }))).toBe(`${prefix}输入 1,200 · 输出 300 tokens（上游报告）`);
  });
  it('adds no window prefix when the scope was never reported', () => {
    expect(usageText(usage({ scope: null }))).toBe('输入 1,200 · 输出 300 tokens（上游报告）');
  });
  it.each<[boolean | null, string]>([
    [true, '（含缓存）'], [false, '（不含缓存读取）'], [null, ''],
  ])('states whether the input count contains cache reads (%s)', (input_includes_cache, note) => {
    expect(usageText(usage({ scope: 'turn_total', input_includes_cache }))).toBe(`本轮合计 · 输入 1,200${note} · 输出 300 tokens（上游报告）`);
  });
  it('keeps unknown numbers unknown and a reported 0 as a known value', () => {
    expect(usageText(usage({ input_tokens: null, output_tokens: null }))).toBe('输入 未知 · 输出 未知 tokens（上游报告）');
    expect(usageText(usage({ input_tokens: 0, output_tokens: 0 }))).toBe('输入 0 · 输出 0 tokens（上游报告）');
  });
  it('shows a cost only when one was reported, with the existing precision rule', () => {
    expect(usageText(usage({ scope: 'turn_total', input_includes_cache: false, cost_usd: 0.004 }))).toBe('本轮合计 · 输入 1,200（不含缓存读取） · 输出 300 tokens · 本轮费用 $0.0040（上游报告）');
    expect(usageText(usage({ cost_usd: 1.5 }))).toBe('输入 1,200 · 输出 300 tokens · 费用 $1.50（上游报告）');
    expect(usageText(usage({ cost_usd: 0 }))).toBe('输入 1,200 · 输出 300 tokens · 费用 $0.0000（上游报告）');
    expect(usageText(usage({ cost_usd: null }))).not.toContain('费用');
  });
  it('says usage is unknown when the turn has no report', () => {
    expect(usageText(null)).toBe('用量未知');
  });
  it('labels a native running total as the session total beside this turn’s cost, never as the turn cost', () => {
    expect(usageText(usage({ scope: 'turn_total', input_includes_cache: false, cost_usd: 0.013, session_cost_usd: 0.271 })))
      .toBe('本轮合计 · 输入 1,200（不含缓存读取） · 输出 300 tokens · 本轮费用 $0.01（原生会话累计 $0.27）（上游报告）');
    expect(usageText(usage({ scope: 'turn_total', cost_usd: null, session_cost_usd: 0.318 })))
      .toBe('本轮合计 · 输入 1,200 · 输出 300 tokens · 本轮费用未知（原生会话累计 $0.32）（上游报告）');
    expect(usageText(usage({ scope: 'last_message', cost_usd: 0.002, session_cost_usd: null })))
      .toBe('最后一条消息 · 输入 1,200 · 输出 300 tokens · 费用 $0.0020（上游报告）');
    // ACP: last-message tokens next to the session's running total, which is never shown as a turn cost.
    expect(usageText(usage({ scope: 'last_message', input_includes_cache: false, cost_usd: null, session_cost_usd: 0.0456 })))
      .toBe('最后一条消息 · 输入 1,200（不含缓存读取） · 输出 300 tokens · 费用未知（原生会话累计 $0.05）（上游报告）');
  });
});

describe('session model', () => {
  const failed = (category: string) => ({ code: 'acp_prompt_rejected', category, source: 'native', message: null, truncated: false });
  it('uses only the turn’s recorded session model and leaves missing historical identities unknown', () => {
    expect(turnModelText({ observed_model: 'vendor/old-model' })).toBe('原生会话使用 vendor/old-model');
    expect(turnModelText({ observed_model: null })).toBe('该轮模型未记录');
    expect(turnModelText({})).toBe('该轮模型未记录');
  });
  it('explains the verified OpenCode session-model behavior without applying it to other runtimes', () => {
    const opencode = { runtime: 'opencode' };
    expect(sessionModelHint({ observed_model: 'vendor/old-model', error: failed('model_unavailable') }, opencode))
      .toBe('原生会话沿用模型 vendor/old-model，修改原生默认模型只影响新会话。');
    expect(sessionModelHint({ observed_model: null, error: failed('model_unavailable') }, opencode))
      .toBe('OpenCode 原生会话沿用记录的模型，修改原生默认模型只影响新会话。');
    // Auth failures show sign-in guidance; other failures, the dedicated runtimes or an unknown instance get no hint.
    expect(sessionModelHint({ observed_model: 'm', error: failed('auth_required') }, opencode)).toContain('opencode providers login');
    expect(sessionModelHint({ observed_model: 'm', error: failed('rate_limited') }, opencode)).toBeNull();
    expect(sessionModelHint({ observed_model: 'm', error: null }, opencode)).toBeNull();
    expect(sessionModelHint({ observed_model: 'm', error: failed('model_unavailable') }, { runtime: 'codex' })).toBeNull();
    expect(sessionModelHint({ observed_model: 'm', error: failed('model_unavailable') }, { runtime: 'pi' })).toBeNull();
    expect(sessionModelHint({ observed_model: 'm', error: failed('model_unavailable') }, { runtime: 'gemini' })).toBeNull();
    expect(sessionModelHint({ observed_model: 'm', error: failed('model_unavailable') })).toBeNull();
  });
});

it('distinguishes the attempt’s requested effort, native report and missing evidence', () => {
  expect(turnEffortText({})).toBe('思考深度未记录');
  expect(turnEffortText({ requested_effort: null, observed_effort: null })).toBe('思考深度未记录');
  expect(turnEffortText({ requested_effort: 'high' })).toBe('请求思考 high · 实际深度未报告');
  expect(turnEffortText({ requested_effort: 'med' })).toBe('请求思考 medium · 实际深度未报告');
  expect(turnEffortText({ observed_effort: 'none' })).toBe('思考 none（原生报告）');
  expect(turnEffortText({ observed_effort: 'max', requested_effort: 'max' })).toBe('思考 max（原生报告）');
  expect(turnEffortText({ observed_effort: 'disabled' })).toBe('思考 off（原生报告）');
  expect(turnEffortText({ requested_effort: 'high', observed_effort: 'high' })).toBe('思考 high（原生报告）');
  expect(turnEffortText({ requested_effort: 'med', observed_effort: 'medium' })).toBe('思考 medium（原生报告）');
  expect(turnEffortText({ requested_effort: 'high', observed_effort: 'medium' })).toBe('思考 medium（原生报告） · 请求 high');
});

it('keeps the compact effort summary accurate about requests, native reports and mismatches', () => {
  expect(turnEffortSummary({})).toBeNull();
  expect(turnEffortSummary({ requested_effort: null, observed_effort: null })).toBeNull();
  expect(turnEffortSummary({ requested_effort: 'high' })).toBe('请求 high');
  expect(turnEffortSummary({ requested_effort: 'med' })).toBe('请求 medium');
  expect(turnEffortSummary({ observed_effort: 'none' })).toBe('思考 none');
  expect(turnEffortSummary({ requested_effort: 'max', observed_effort: 'max' })).toBe('思考 max');
  expect(turnEffortSummary({ requested_effort: 'high', observed_effort: 'high' })).toBe('思考 high');
  expect(turnEffortSummary({ requested_effort: 'High', observed_effort: 'high' })).toBe('思考 high');
  expect(turnEffortSummary({ requested_effort: 'high', observed_effort: 'medium' })).toBe('思考 medium · 请求 high');
});

describe('turn failure text', () => {
  const error = { code: 'codex_turn_failed', category: 'model_unavailable', source: 'native', message: '\n  first line  \nsecond', truncated: false };
  it('names the category without changing the failure, and unknown categories read as other', () => {
    expect(turnErrorTitle(error)).toBe('本轮失败 · 模型不可用');
    for (const [category, label] of [['auth_required', '需要登录或认证'], ['quota_exceeded', '额度不足'], ['rate_limited', '请求过于频繁'], ['upstream_transient', '上游暂时不可用'], ['other', '其他错误'], ['future', '其他错误']]) {
      expect(turnErrorTitle({ ...error, category })).toBe(`本轮失败 · ${label}`);
    }
  });
  it('shows the first non-empty line, cut by characters, or the code when there is no reason', () => {
    expect(turnErrorSummary(error)).toBe('first line');
    expect(turnErrorSummary({ ...error, message: '模型'.repeat(5) }, 4)).toBe('模型模型…');
    expect(turnErrorSummary({ ...error, message: null })).toBe('原生未提供原因（错误码 codex_turn_failed）。');
    expect(turnErrorSummary({ ...error, message: ' \n ' })).toBe('原生未提供原因（错误码 codex_turn_failed）。');
  });
  it('names the source of the reason', () => {
    expect([turnErrorSource('native'), turnErrorSource('stderr'), turnErrorSource('none'), turnErrorSource('later')])
      .toEqual(['原生终态', '进程错误输出', '无原生说明', '未知来源']);
  });
});

describe('pending activity status', () => {
  const pending = { status: 'pending', kind: 'command' };
  it('does not infer permission or execution from pending, even while the owning turn runs', () => {
    expect(activityStatus(pending, 'running')).toEqual({ label: '等待原生反馈', tone: 'pending' });
    expect(activityStatus(pending, null)).toEqual({ label: '等待原生反馈', tone: 'pending' });
    expect(activityStatus(pending, 'running').label).not.toBe('运行中');
  });
  it('explains which native facts have not been observed yet', () => {
    expect(activityStatusHelp(pending, 'running')).toBe('还没有收到原生反馈。');
    expect(activityStatusHelp(pending, null)).toBe('还没有收到原生反馈。');
  });
  it('leaves the plan branch untouched', () => {
    // Plans keep their own wording; only their "started" revision counts as in progress.
    expect(activityStatus({ status: 'pending', kind: 'plan' }, 'running')).toEqual({ label: '已更新', tone: 'muted' });
    expect(activityStatus({ status: 'started', kind: 'plan' }, 'running')).toEqual({ label: '更新中', tone: 'running' });
    expect(activityStatusHelp({ status: 'pending', kind: 'plan' }, 'running')).toBeNull();
  });
});

describe('isHiddenInternalRecoveryNoise', () => {
  const labStatus = (overrides: Partial<Message> = {}): Message => ({
    id: 'recovery-1',
    sequence: '1',
    author: 'lab',
    instance_id: null,
    task_id: null,
    run_id: null,
    kind: 'status',
    text: '',
    delivery: 'processed',
    delivery_applicable: false,
    recipient: null,
    turn_id: null,
    ...overrides,
  });

  it('matches legacy Lab recovery status diagnostics in text or display_text', () => {
    expect(isHiddenInternalRecoveryNoise(labStatus({ text: '原生恢复进程在投递新输入前退出。' }))).toBe(true);
    expect(isHiddenInternalRecoveryNoise(labStatus({ text: '补充前缀：原生恢复进程在投递新输入前退出（exit 1）' }))).toBe(true);
    expect(isHiddenInternalRecoveryNoise(labStatus({
      text: 'raw',
      display_text: 'Lab 重开时，本次恢复尚未确认就绪，新输入没有投递；请直接继续。',
    }))).toBe(true);
    expect(isHiddenInternalRecoveryNoise(labStatus({ text: '原生 Agent 未能完成启动或握手，请检查配置。' }))).toBe(true);
    expect(isHiddenInternalRecoveryNoise(labStatus({
      text: 'raw',
      display_text: '登记会话和已保存输入保留，请按恢复入口核对。',
    }))).toBe(true);
  });

  it('keeps normal Lab statuses and user/assistant prose mentioning the phrase', () => {
    expect(isHiddenInternalRecoveryNoise(labStatus({ text: '已将模型切换为 gpt-5.4' }))).toBe(false);
    expect(isHiddenInternalRecoveryNoise(labStatus({ author: 'user', kind: 'text', text: '原生恢复进程在投递新输入前退出' }))).toBe(false);
    expect(isHiddenInternalRecoveryNoise(labStatus({ kind: 'text', text: 'Lab 重开时，本次恢复尚未确认就绪' }))).toBe(false);
    expect(isHiddenInternalRecoveryNoise(labStatus({ author: 'user', kind: 'text', text: '原生 Agent 未能完成启动或握手' }))).toBe(false);
    expect(isHiddenInternalRecoveryNoise(labStatus({ kind: 'text', text: '登记会话和已保存输入保留，请按恢复入口核对' }))).toBe(false);
  });
});
