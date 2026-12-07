import { act, fireEvent, render, renderHook, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ChatComposer from './ChatComposer';
import { canReleaseDraft, useComposerQueue, type ComposerQueue } from './useComposerQueue';
import { modelCombination, modelSource, shortModelName, useModelPreferences } from './modelPreferences';
import { insertResourceDraft } from './resourceDraft';
import { instances } from '../test/chatFixtures';
import { feedMessage, turnView } from '../test/feedFixtures';
import type { AttemptObservation } from '../api';
import AssistantText from './transcript/AssistantText';
import { ConversationViewport } from './ConversationViewport';

afterEach(() => localStorage.removeItem('prismlab:model-combinations:v1'));

describe('composer intent and draft queue', () => {
  it('toggles queue intent cleanly and keeps stop separate even while text is present', () => {
    const change = vi.fn(); const stop = vi.fn(); const send = vi.fn();
    const props = { value: '补充约束', onChange: vi.fn(), onSend: send, onStop: stop, canSend: true, canStop: true, running: true, onIntent: change };
    const view = render(<ChatComposer {...props}/>);
    const toggle = screen.getByRole('button', { name: '暂存待发' });
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    expect(toggle).toHaveAttribute('title', '暂存待发');
    fireEvent.click(toggle); expect(change).toHaveBeenCalledWith('queue'); expect(send).not.toHaveBeenCalled();
    view.rerender(<ChatComposer {...props} intent="queue"/>);
    expect(screen.getByRole('button', { name: '暂存待发' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: '暂存待发' })).toHaveAttribute('title', '暂存待发');
    fireEvent.click(screen.getByRole('button', { name: '加入待发送队列' })); expect(send).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '停止本轮' })); expect(stop).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '暂存待发' })); expect(change).toHaveBeenLastCalledWith('supplement');
  });
  it('keeps queues separate by conversation and retains edits when the hook remounts', () => {
    const first = renderHook(() => useComposerQueue('test-q-a')); const second = renderHook(() => useComposerQueue('test-q-b'));
    act(() => { first.result.current.add('第一条', 'turn-c1'); first.result.current.add('第二条', 'turn-c1'); });
    const [firstId, secondId] = first.result.current.items.map(item => item.id);
    expect(second.result.current.items).toEqual([]);
    act(() => first.result.current.edit(firstId, '更新第一条')); act(() => first.result.current.pause('已离开'));
    first.unmount(); const again = renderHook(() => useComposerQueue('test-q-a'));
    expect(again.result.current.items[0].text).toBe('更新第一条'); expect(again.result.current.hold).toBe('已离开');
    act(() => again.result.current.resume()); expect(again.result.current.hold).toBeNull();
    act(() => again.result.current.submitted(firstId, 'request-a'));
    expect(again.result.current.items.map(item => item.text)).toEqual(['第二条']); expect(again.result.current.waitingFor).toBe('request-a');
    act(() => again.result.current.submitted(secondId, 'request-b'));
    expect(again.result.current.items).toEqual([]); expect(again.result.current.waitingFor).toBeNull();
  });
  it('releases only after observed normal completion and never across a hold, unknown result or unprocessed input', () => {
    const queue: ComposerQueue = { items: [{ id: 'q', text: '下一条', afterTurn: 'turn-c1' }], hold: null, waitingFor: null };
    expect(canReleaseDraft(queue, turnView(), [], true)).toBe(true);
    for (const state of ['running', 'interrupted', 'failed', 'reconcile', 'abandoned'] as const) expect(canReleaseDraft(queue, turnView({ state }), [], true)).toBe(false);
    expect(canReleaseDraft(queue, turnView({ id: 'another-turn' }), [], true)).toBe(false);
    expect(canReleaseDraft({ ...queue, hold: '暂停' }, turnView(), [], true)).toBe(false);
    expect(canReleaseDraft(queue, turnView(), [], false)).toBe(false);
    expect(canReleaseDraft(queue, null, [], true)).toBe(false);
    expect(canReleaseDraft(queue, turnView(), [feedMessage({ author: 'user', delivery: 'accepted', delivery_applicable: true })], true)).toBe(false);
    const waiting = { ...queue, waitingFor: 'request-b' };
    expect(canReleaseDraft(waiting, turnView(), [], true)).toBe(false);
    expect(canReleaseDraft(waiting, turnView(), [feedMessage({ id: 'request-b', delivery: 'processed', turn_id: 'turn-c1' })], true)).toBe(true);
  });
  it('opens resources for a standalone slash without sending and preserves a cancelled slash draft', () => {
    const open = vi.fn(); const change = vi.fn(); const send = vi.fn();
    render(<ChatComposer value="前文 " onChange={change} onSend={send} onStop={vi.fn()} canSend canStop={false} onOpenResources={open}/>);
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '前文 /', selectionStart: 4 } });
    expect(open).toHaveBeenCalledWith({ start: 3, end: 4 }); expect(change).toHaveBeenCalledWith('前文 /', expect.any(Object)); expect(send).not.toHaveBeenCalled();
    const selection = { kind: 'prompt' as const, id: 'p', title: '摘要', text: '请归纳证据。' };
    expect(insertResourceDraft('前文 / 后文', selection, { start: 3, end: 4 })).toBe('前文 请归纳证据。 后文');
    expect(insertResourceDraft('原草稿', selection)).toBe('原草稿\n请归纳证据。');
  });
});

describe('model combination identity', () => {
  const observation = { attribution: 'lab_channel', channel_id: 'ch-a', channel_version: '2', channel_label: '测试渠道', source_kind: 'direct_local' } as AttemptObservation;
  it('keys model/channel/native-effort/Agent together and keeps uncertain sources distinct', () => {
    const source = modelSource(instances[0], observation);
    const item = modelCombination(instances[0], 'same-model', source);
    expect(item.key).not.toBe(modelCombination(instances[0], 'same-model', { ...source, key: 'channel:ch-b:2' }).key);
    expect(item.key).not.toBe(modelCombination(instances[1], 'same-model', source).key);
    expect(item.effort).toBe('native'); expect(source.evidence).toBe('last_run');
    expect(modelSource(instances[0], { ...observation, attribution: 'drifted' }).evidence).toBe('unknown');
    expect(modelSource(instances[0]).key).not.toBe(modelSource(instances[1]).key);
  });
  it('persists favorites and deduplicated recent combinations without changing runtime configuration', () => {
    const item = modelCombination(instances[0], 'model-a', modelSource(instances[0], observation));
    const hook = renderHook(useModelPreferences);
    act(() => { hook.result.current.toggle(item); hook.result.current.remember(item); hook.result.current.remember(item); });
    expect(hook.result.current.favorites).toEqual([item]); expect(hook.result.current.recent).toEqual([item]);
    hook.unmount(); const next = renderHook(useModelPreferences); expect(next.result.current.favorites[0].source.label).toBe('测试渠道');
    act(() => next.result.current.toggle(item)); expect(next.result.current.favorites).toEqual([]);
    expect(shortModelName('provider/gpt-6.1-sol')).toBe('GPT 6.1 sol'); expect(shortModelName(null)).toBe('原生模型');
  });
  it('retains old favorite identities without treating a persisted verified flag as current channel evidence', () => {
    const old = { ...modelCombination(instances[0], 'model-old', modelSource(instances[0], observation)), source: { key: 'channel:ch-a:2', label: '旧渠道', verified: true } };
    localStorage.setItem('prismlab:model-combinations:v1', JSON.stringify({ favorites: [old], recent: [] }));
    const hook = renderHook(useModelPreferences);
    expect(hook.result.current.favorites[0].key).toBe(old.key); expect(hook.result.current.favorites[0].source).toEqual({ key: 'channel:ch-a:2', label: '旧渠道', evidence: 'unknown' });
  });
});

it('keeps both latest and historical long replies complete without losing copy actions', () => {
  const text = `开头说明\n\n${'证据段落。'.repeat(600)}\n\n结尾标记`;
  const view = render(<AssistantText text={text} messageId="long"/>);
  expect(screen.queryByRole('button', { name: '展开全文' })).not.toBeInTheDocument(); expect(screen.getByText('结尾标记')).toBeVisible();
  expect(screen.getByRole('button', { name: '复制消息' })).toBeVisible();
  view.rerender(<AssistantText text={text} messageId="long" historical/>);
  expect(screen.queryByRole('button', { name: '展开全文' })).not.toBeInTheDocument();
  expect(screen.getByText('结尾标记')).toBeVisible();
  expect(screen.getByRole('button', { name: '复制消息' })).toBeVisible();
});

it('searches loaded messages, highlights the match and keeps search navigation focused while locating the answer', () => {
  const text = `${'背景说明。'.repeat(500)}\n\n稀疏检索的实验依据`;
  render(<ConversationViewport changeKey="search-1" directory={[{ key: 'message:user-1', label: '讨论实验' }]} searchable={[{ key: 'message:answer-1', label: '实验结果', text, author: '实验助手' }]}><AssistantText text={text} messageId="answer-1" historical/></ConversationViewport>);
  fireEvent.click(screen.getByRole('button', { name: '搜索对话' }));
  const search = screen.getByRole('searchbox', { name: '搜索对话消息' }); fireEvent.change(search, { target: { value: '稀疏检索' } });
  expect(screen.getByText('已加载消息 · 1 处匹配')).toBeVisible(); expect(document.querySelector('mark')).toHaveTextContent('稀疏检索');
  fireEvent.keyDown(search, { key: 'Enter' });
  expect(screen.getByRole('navigation', { name: '对话目录' })).toBeVisible(); expect(search).toHaveFocus();
  expect(screen.getByRole('button', { name: '查看匹配列表' })).toHaveAttribute('aria-expanded', 'false');
  expect(screen.getByText('稀疏检索的实验依据')).toBeVisible();
  fireEvent.keyDown(search, { key: 'Escape' }); expect(screen.queryByRole('navigation', { name: '对话目录' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: '搜索对话' })); expect(screen.getByRole('searchbox', { name: '搜索对话消息' })).toHaveValue('稀疏检索');
  fireEvent.change(screen.getByRole('searchbox', { name: '搜索对话消息' }), { target: { value: '不存在' } }); expect(screen.getByText('未找到匹配消息。')).toBeVisible();
});
