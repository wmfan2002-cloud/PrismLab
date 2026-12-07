import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import { Blob as NodeBlob } from 'node:buffer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, worker } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import { fileMaterial, material } from '../test/materialFixtures';
import MaterialDock from './MaterialDock';
import type { MaterialView } from './types';
import { materialReadingKey, type MaterialReadingState } from './reading';

beforeEach(() => {
  vi.stubGlobal('Blob', NodeBlob);
  vi.stubGlobal('URL', class extends URL {
    static createObjectURL = vi.fn(() => 'blob:dock-test');
    static revokeObjectURL = vi.fn();
  });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

function backend(value = material(), projectId = 'p', conversationId = 'team-a') {
  const api = new ApiClient('test').forConversation(projectId, conversationId);
  const read = vi.spyOn(api, 'material').mockResolvedValue(value);
  const content = vi.spyOn(api, 'materialContent').mockImplementation(async () => new Response('method,score\nbase,0.4\nnew,0.6').blob());
  vi.spyOn(api, 'materialComments').mockReturnValue({ list: vi.fn(async ref => ({ material: ref, latest_material_version: ref.version, items: [], total: 0, open: 0, next_after: null, max_text_bytes: 16000 })) } as unknown as ReturnType<ApiClient['materialComments']>);
  const taskRead = vi.fn().mockResolvedValue(task({ project_id: projectId }));
  vi.spyOn(api, 'forProject').mockReturnValue({ task: taskRead } as unknown as ApiClient);
  const failure = vi.fn(); const openDetails = vi.fn(); const openRun = vi.fn(); const unpin = vi.fn();
  const props = { api, projectId, target: { material_id: value.material_id, version: value.version }, instances, connected: true, onFailure: failure, onOpenDetails: openDetails, onOpenRun: openRun, onUnpin: unpin };
  return { api, read, content, taskRead, failure, openDetails, openRun, unpin, props };
}

describe('pinned material versions beside the chat', () => {
  it('restores cached table bytes and both scroll axes after an offline remount', async () => {
    const b = backend(fileMaterial({ origin: null })); b.content.mockImplementation(async () => new Response('method,score\n' + Array.from({ length: 100 }, (_, index) => `row-${index},0.6`).join('\n')).blob());
    const reading: MaterialReadingState = { key: materialReadingKey('p', 'team-a', b.props.target), positions: {} };
    const view = render(<MaterialDock {...b.props} reading={reading}/>); await screen.findByRole('cell', { name: 'row-99' });
    const table = screen.getByRole('region', { name: /的数据表$/ }); table.scrollTop = 125; table.scrollLeft = 77; fireEvent.scroll(table); view.unmount();
    render(<MaterialDock {...b.props} reading={reading} connected={false}/>); expect(await screen.findByRole('cell', { name: 'row-99' })).toBeVisible();
    expect(screen.getByRole('region', { name: /的数据表$/ }).scrollTop).toBe(125); expect(screen.getByRole('region', { name: /的数据表$/ }).scrollLeft).toBe(77);
    expect(b.content).toHaveBeenCalledOnce(); expect(b.read).toHaveBeenCalledOnce(); expect(screen.getByRole('button', { name: '下载此版本' })).toBeEnabled();
  });
  it('rejects a cached reader belonging to another conversation even for identical material IDs and versions', async () => {
    const a = backend(material({ content: { ...material().content, text: '第一组固定正文' } }));
    const reading: MaterialReadingState = { key: materialReadingKey('p', 'team-a', a.props.target), positions: {} };
    const view = render(<MaterialDock {...a.props} reading={reading}/>); await screen.findByText('第一组固定正文'); view.unmount();
    const b = backend(material(), 'p', 'team-b'); render(<MaterialDock {...b.props} reading={reading} connected={false}/>);
    expect(screen.queryByText('第一组固定正文')).not.toBeInTheDocument(); expect(screen.getByText('资料标题未载入')).toBeVisible(); expect(b.read).not.toHaveBeenCalled(); expect(b.content).not.toHaveBeenCalled();
  });
  it('keeps the selected old version when a newer one exists and opens details with the exact reference', async () => {
    const old = material({ version: '9007199254740993', latest_version: '9007199254740994', content: { ...material().content, text: '保存时的分析依据。' } });
    const b = backend(old); const view = render(<MaterialDock {...b.props}/>);
    expect(await screen.findByText('保存时的分析依据。')).toBeVisible();
    expect(screen.getByText('v9007199254740993')).toBeVisible(); expect(screen.queryByText('v9007199254740994')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '查看当前 v9007199254740994' })).toBeVisible();
    view.rerender(<MaterialDock {...b.props} target={{ ...b.props.target }}/>);
    expect(b.read).toHaveBeenCalledExactlyOnceWith('p', old.material_id, old.version);
    fireEvent.click(screen.getByRole('button', { name: '查看完整资料' })); expect(b.openDetails).toHaveBeenCalledWith({ material_id: old.material_id, version: old.version });
    fireEvent.click(screen.getByRole('button', { name: '取消固定' })); expect(b.unpin).toHaveBeenCalledOnce();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: /编辑|发布/ })).not.toBeInTheDocument();
  });

  it('ignores a late metadata reply after another version is pinned', async () => {
    const first = material({ content: { ...material().content, text: '先前版本正文。' } });
    const second = material({ version: '2', latest_version: '2', title: '重新选择的分析', content: { ...material().content, text: '新选择的准确正文。' } });
    const b = backend(first); let deliver!: (value: MaterialView) => void;
    b.read.mockImplementationOnce(() => new Promise(resolve => { deliver = resolve; })).mockResolvedValue(second);
    const view = render(<MaterialDock {...b.props}/>);
    view.rerender(<MaterialDock {...b.props} target={{ material_id: second.material_id, version: '2' }}/>);
    expect(await screen.findByText('新选择的准确正文。')).toBeVisible(); await act(async () => deliver(first));
    expect(screen.queryByText('先前版本正文。')).not.toBeInTheDocument(); expect(screen.getByText('v2')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看完整资料' })); expect(b.openDetails).toHaveBeenCalledWith({ material_id: second.material_id, version: '2' });
  });

  it.each([{ projectId: 'p', conversationId: 'team-b' }, { projectId: 'other-project', conversationId: 'team-a' }])('does not reuse same-ID/version content in scope $projectId/$conversationId', async ({ projectId, conversationId }) => {
    const a = backend(material({ content: { ...material().content, text: '第一组私有资料。' } }));
    const b = backend(material({ content: { ...material().content, text: '另一作用域的资料。' } }), projectId, conversationId);
    let deliver!: (value: MaterialView) => void; b.read.mockImplementationOnce(() => new Promise(resolve => { deliver = resolve; }));
    const view = render(<MaterialDock {...a.props}/>); expect(await screen.findByText('第一组私有资料。')).toBeVisible();
    view.rerender(<MaterialDock {...b.props}/>); expect(screen.queryByText('第一组私有资料。')).not.toBeInTheDocument();
    expect(screen.getByRole('heading', { name: '资料标题未载入' })).toBeVisible();
    await act(async () => deliver(material({ content: { ...material().content, text: '另一作用域的资料。' } })));
    expect(screen.getByText('另一作用域的资料。')).toBeVisible(); expect(b.read).toHaveBeenCalledWith(projectId, 'material-plan', '1');
  });

  it('preserves loaded text on disconnect and read failure, retrying only the pinned version', async () => {
    const value = material({ latest_version: '2' }); const b = backend(value);
    const view = render(<MaterialDock {...b.props}/>); expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible();
    view.rerender(<MaterialDock {...b.props} connected={false}/>); expect(screen.getByText('连接中断，已读取的 v1 内容保留。')).toBeVisible();
    b.read.mockRejectedValueOnce(new ApiError('storage', '固定版本暂时不可读。', 503));
    view.rerender(<MaterialDock {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('固定版本暂时不可读。');
    expect(screen.getByText('先核对基线，再做对照实验。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
    expect(b.read).toHaveBeenCalledTimes(3); expect(b.read.mock.calls.every(call => call[2] === '1')).toBe(true); expect(b.failure).toHaveBeenCalledOnce();
  });

  it('retains the exact reference when its first read fails without exposing opaque IDs as the title', async () => {
    const b = backend(material({ material_id: 'material-opaque-long-identifier' })); b.read.mockRejectedValue(new ApiError('not_found', '此版本未找到。', 404));
    render(<MaterialDock {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('此版本未找到。');
    expect(screen.getByRole('heading', { name: '资料标题未载入' })).toBeVisible(); expect(screen.queryByText('material-opaque-long-identifier')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看完整资料' })); expect(b.openDetails).toHaveBeenCalledWith(b.props.target);
    fireEvent.click(screen.getByRole('button', { name: '取消固定' })); expect(b.unpin).toHaveBeenCalledOnce(); expect(b.content).not.toHaveBeenCalled();
  });

  it('rejects mismatched metadata instead of displaying the latest version under the pinned label', async () => {
    const b = backend(); b.read.mockResolvedValue(material({ version: '2', latest_version: '2', content: { ...material().content, text: '不应被代入的新版。' } }));
    render(<MaterialDock {...b.props}/>); expect(await screen.findByRole('alert')).toHaveTextContent('返回的资料与固定版本不一致');
    expect(screen.queryByText('不应被代入的新版。')).not.toBeInTheDocument(); expect(screen.getByText('v1')).toBeVisible(); expect(b.content).not.toHaveBeenCalled();
  });

  it('shows an offline unread state, then reads the same exact reference after reconnect', async () => {
    const b = backend(); const view = render(<MaterialDock {...b.props} connected={false}/>);
    expect(screen.getByText('连接恢复后才能读取固定的 v1。')).toBeVisible(); expect(b.read).not.toHaveBeenCalled();
    view.rerender(<MaterialDock {...b.props}/>); expect(await screen.findByText('先核对基线，再做对照实验。')).toBeVisible();
    expect(b.read).toHaveBeenCalledExactlyOnceWith('p', 'material-plan', '1');
  });

  it('previews and downloads saved file bytes without requiring a connection after they were loaded', async () => {
    const value = fileMaterial({ origin: null }); const b = backend(value); const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    const view = render(<MaterialDock {...b.props}/>); expect(await screen.findByRole('cell', { name: '0.6' })).toBeVisible();
    expect(b.content).toHaveBeenCalledWith('p', value.material_id, '1', expect.any(AbortSignal));
    view.rerender(<MaterialDock {...b.props} connected={false}/>); expect(screen.getByRole('cell', { name: '0.6' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '下载此版本' })); await waitFor(() => expect(click).toHaveBeenCalledOnce());
    expect(b.content).toHaveBeenCalledOnce(); view.unmount(); expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:dock-test');
  });

  it('keeps cached file download available when a reconnect refresh is cancelled by another disconnect', async () => {
    const b = backend(fileMaterial({ origin: null })); const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    const view = render(<MaterialDock {...b.props}/>); expect(await screen.findByRole('cell', { name: '0.6' })).toBeVisible();
    view.rerender(<MaterialDock {...b.props} connected={false}/>);
    b.content.mockImplementation(() => new Promise(() => undefined)); view.rerender(<MaterialDock {...b.props}/>);
    await waitFor(() => expect(b.content).toHaveBeenCalledTimes(2)); const signal = b.content.mock.calls[1][3];
    view.rerender(<MaterialDock {...b.props} connected={false}/>); expect(signal?.aborted).toBe(true);
    expect(screen.getByRole('cell', { name: '0.6' })).toBeVisible(); expect(screen.getByRole('button', { name: '下载此版本' })).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '下载此版本' })); await waitFor(() => expect(click).toHaveBeenCalledOnce());
    expect(b.content).toHaveBeenCalledTimes(2);
  });

  it('cancels pending Blob reads on disconnect and unmount without reporting a failed write', async () => {
    const b = backend(fileMaterial({ origin: null })); b.content.mockImplementation((_project, _id, _version, signal) => new Promise((_resolve, reject) => signal!.addEventListener('abort', () => reject(new Error('aborted')))));
    const view = render(<MaterialDock {...b.props}/>); await waitFor(() => expect(b.content).toHaveBeenCalledOnce());
    const first = b.content.mock.calls[0][3]; view.rerender(<MaterialDock {...b.props} connected={false}/>); expect(first?.aborted).toBe(true);
    view.rerender(<MaterialDock {...b.props}/>); await waitFor(() => expect(b.content).toHaveBeenCalledTimes(2));
    const second = b.content.mock.calls[1][3]; view.unmount(); expect(second?.aborted).toBe(true);
    await act(async () => undefined); expect(b.failure).not.toHaveBeenCalled();
  });

  it('cancels previous-team Blob reads when the same material and version exist in another team', async () => {
    const value = fileMaterial({ origin: null }); const a = backend(value); const b = backend(value, 'p', 'team-b');
    a.content.mockImplementation(() => new Promise(() => undefined)); b.content.mockImplementation(async () => new Response('method,score\nteam-b,0.8').blob());
    const view = render(<MaterialDock {...a.props}/>); await waitFor(() => expect(a.content).toHaveBeenCalledOnce());
    const signal = a.content.mock.calls[0][3]; view.rerender(<MaterialDock {...b.props}/>);
    expect(await screen.findByRole('cell', { name: 'team-b' })).toBeVisible(); expect(signal?.aborted).toBe(true);
    expect(b.content).toHaveBeenCalledWith('p', value.material_id, '1', expect.any(AbortSignal));
  });

  it('uses only a local origin for an exact source-run jump even if the worker has a newer run', async () => {
    const b = backend(material({ origin: { task_id: worker.task_id, run_id: 'run-old', revision: 1 } }));
    render(<MaterialDock {...b.props} workers={[{ ...worker, run_id: 'run-new', revision: 3 }]}/>);
    const source = await screen.findByRole('region', { name: '固定资料来源' });
    fireEvent.click(within(source).getByRole('button', { name: '查看来源运行' })); expect(b.openRun).toHaveBeenCalledWith(worker.task_id, 'run-old');
    expect(within(source).getByText('要求 r1 · 运行记录未载入')).toBeVisible();
    expect(b.taskRead).toHaveBeenCalledWith(worker.task_id);
  });

  it('does not resolve an imported material source as a same-ID task in this team', async () => {
    const source = { publication_id: 'source-publication', project_id: 'p', conversation_id: 'source-team', conversation_name: '补充实验', material_id: 'source-material', version: '7', origin: { task_id: worker.task_id, run_id: worker.run_id, revision: 2 } };
    const b = backend(material({ shared_source: source, origin: null })); render(<MaterialDock {...b.props} workers={[worker]}/>);
    expect(await screen.findByText('来自「补充实验」')).toBeVisible(); expect(screen.getByText('源版本 v7')).toBeVisible();
    expect(screen.queryByRole('button', { name: '查看来源运行' })).not.toBeInTheDocument(); expect(b.taskRead).not.toHaveBeenCalled();
    const provenance = screen.getByRole('region', { name: '固定资料来源' }); expect(within(provenance).getByText(worker.task_id)).not.toBeVisible();
    fireEvent.click(within(provenance).getByText('技术详情')); expect(within(provenance).getByText(worker.task_id)).toBeVisible();
  });

  it('keeps a task-only origin readable without fabricating a run action', async () => {
    const b = backend(material({ origin: { task_id: worker.task_id, run_id: null, revision: 1 } })); render(<MaterialDock {...b.props}/>);
    expect(await screen.findByRole('region', { name: '固定资料来源' })).toBeVisible(); expect(screen.queryByRole('button', { name: '查看来源运行' })).not.toBeInTheDocument();
    expect(b.openRun).not.toHaveBeenCalled();
  });

  it('keeps exact versions and independent reading positions in open tabs', async () => {
    const first = material({ title: '报告', content: { ...material().content, text: '第一版正文' } });
    const second = material({ version: '2', latest_version: '2', title: '报告', content: { ...material().content, text: '第二版正文' } });
    const b = backend(first); b.read.mockImplementation(async (_project, _id, version) => version === '2' ? second : first);
    const tabs = [{ material_id: first.material_id, version: '1' }, { material_id: first.material_id, version: '2' }];
    const readings = Object.fromEntries(tabs.map(ref => { const key = materialReadingKey('p', 'team-a', ref); return [key, { key, positions: {} } as MaterialReadingState]; }));
    const select = vi.fn(); const closeTab = vi.fn();
    const view = render(<MaterialDock {...b.props} tabs={tabs} readings={readings} onSelect={select} onCloseTab={closeTab}/>);
    await screen.findByText('第一版正文'); const reader = screen.getByRole('region', { name: '固定资料阅读区' }); reader.scrollTop = 180; fireEvent.scroll(reader);
    const firstTab = screen.getByRole('tab', { name: '报告 · v1' }); fireEvent.keyDown(firstTab, { key: 'ArrowRight' }); expect(select).toHaveBeenLastCalledWith(tabs[1]);
    view.rerender(<MaterialDock {...b.props} target={tabs[1]} tabs={tabs} readings={readings} onSelect={select} onCloseTab={closeTab}/>);
    await screen.findByText('第二版正文'); expect(reader.scrollTop).toBe(0); reader.scrollTop = 73; fireEvent.scroll(reader);
    view.rerender(<MaterialDock {...b.props} target={tabs[0]} tabs={tabs} readings={readings} onSelect={select} onCloseTab={closeTab}/>);
    await screen.findByText('第一版正文'); expect(reader.scrollTop).toBe(180); expect(screen.getByRole('tab', { name: '报告 · v1' })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(screen.getByRole('button', { name: '关闭报告 v2' })); expect(closeTab).toHaveBeenCalledExactlyOnceWith(tabs[1]); expect(b.unpin).not.toHaveBeenCalled();
    expect(screen.queryByRole('heading', { name: '报告' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '关闭阅读面板' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '收起阅读区' })); expect(b.unpin).toHaveBeenCalledOnce();
  });

  it('adds an explicitly chosen current or input version to the reader, preserving the active saved version until selection', async () => {
    const source = material({ material_id: 'source', title: '比较口径', version: '3', latest_version: '4', inputs: [] });
    const value = material({ title: '报告', latest_version: '2', inputs: [{ material_id: 'source', version: '3' }] });
    const b = backend(value); b.read.mockImplementation(async (_project, id) => id === 'source' ? source : value);
    const select = vi.fn(); render(<MaterialDock {...b.props} onSelect={select}/>);
    await screen.findByText('先核对基线，再做对照实验。'); expect(screen.getByText('v1')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看当前 v2' })); expect(select).toHaveBeenLastCalledWith({ material_id: value.material_id, version: '2' });
    fireEvent.click(screen.getByText('使用的资料 · 1 份')); await screen.findByText('使用 v3 · 当前 v4');
    fireEvent.click(screen.getByRole('button', { name: '查看使用的 v3' })); expect(select).toHaveBeenLastCalledWith({ material_id: 'source', version: '3' });
    fireEvent.click(screen.getByRole('button', { name: '查看当前 v4' })); expect(select).toHaveBeenLastCalledWith({ material_id: 'source', version: '4' }); expect(b.openDetails).not.toHaveBeenCalled();
  });

  it.each([0, 1])('keeps focus on the selected remaining version after closing tab %s and inactive tabs', async activeIndex => {
    const value = material({ title: '报告' }); const b = backend(value);
    b.read.mockImplementation(async (_project, _id, version) => ({ ...value, version: version ?? value.version }));
    const initialTabs = ['1', '2', '3'].map(version => ({ material_id: value.material_id, version }));
    function Reader() {
      const [tabs, setTabs] = useState(initialTabs); const [target, setTarget] = useState(initialTabs[activeIndex]);
      return <MaterialDock {...b.props} target={target} tabs={tabs} onSelect={setTarget} onCloseTab={ref => {
        const index = tabs.indexOf(ref); const remaining = tabs.filter(item => item !== ref); setTabs(remaining);
        if (ref === target && remaining.length) setTarget(remaining[Math.max(0, index - 1)]);
      }}/>;
    }
    render(<Reader/>); const closeActive = await screen.findByRole('button', { name: `关闭报告 v${activeIndex + 1}` });
    closeActive.focus(); fireEvent.click(closeActive);
    const selectedVersion = activeIndex === 0 ? '2' : '1';
    expect(await screen.findByRole('tab', { name: `报告 · v${selectedVersion}` })).toHaveFocus();
    expect(screen.getByRole('tab', { name: `报告 · v${selectedVersion}` })).toHaveAttribute('aria-selected', 'true');
    const closeInactive = screen.getByRole('button', { name: '关闭资料标题未载入 v3' }); closeInactive.focus(); fireEvent.click(closeInactive);
    expect(screen.getByRole('tab', { name: `报告 · v${selectedVersion}` })).toHaveFocus(); expect(b.unpin).not.toHaveBeenCalled();
    const closeLast = screen.getByRole('button', { name: `关闭报告 v${selectedVersion}` }); closeLast.focus(); fireEvent.click(closeLast);
    expect(b.unpin).toHaveBeenCalledOnce();
  });

  it('reveals the complete selected tab after its long title loads without taking keyboard focus from it', async () => {
    const first = material({ title: '首份资料', origin: null });
    const second = material({ version: '2', latest_version: '2', title: '研究附录与补充实验的完整详细记录', origin: null });
    const b = backend(first); let deliver!: (value: MaterialView) => void;
    b.read.mockImplementation((_project, _id, version) => version === '2' ? new Promise<MaterialView>(resolve => { deliver = resolve; }) : Promise.resolve(first));
    const tabs = [{ material_id: first.material_id, version: '1' }, { material_id: second.material_id, version: '2' }];
    const select = vi.fn(); const close = vi.fn();
    const view = render(<MaterialDock {...b.props} tabs={tabs} onSelect={select} onCloseTab={close}/>);
    const firstTab = await screen.findByRole('tab', { name: '首份资料 · v1' }); const secondTab = screen.getAllByRole('tab')[1];
    const completeTab = secondTab.parentElement!; const reveal = vi.fn(); completeTab.scrollIntoView = reveal;
    firstTab.focus(); fireEvent.keyDown(firstTab, { key: 'End' }); expect(secondTab).toHaveFocus();
    view.rerender(<MaterialDock {...b.props} target={tabs[1]} tabs={tabs} onSelect={select} onCloseTab={close}/>);
    expect(reveal).toHaveBeenCalledWith({ block: 'nearest', inline: 'nearest' }); reveal.mockClear();
    await act(async () => deliver(second));
    expect(reveal).toHaveBeenCalledWith({ block: 'nearest', inline: 'nearest' });
    expect(within(completeTab).getByRole('button', { name: `关闭${second.title} v2` })).toBeVisible();
    expect(screen.getByRole('tab', { name: `${second.title} · v2` })).toHaveFocus();
    reveal.mockClear(); view.rerender(<MaterialDock {...b.props} target={tabs[1]} tabs={tabs} onSelect={select} onCloseTab={close} visible={false}/>);
    expect(reveal).not.toHaveBeenCalled();
    view.rerender(<MaterialDock {...b.props} target={tabs[1]} tabs={tabs} onSelect={select} onCloseTab={close}/>);
    expect(reveal).toHaveBeenCalledWith({ block: 'nearest', inline: 'nearest' });
  });
});
