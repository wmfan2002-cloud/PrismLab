import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import type { ToolResourceRef } from '../customization/types';
import type { ResourceView } from './types';
import PinnedResourceSelection from './PinnedResourceSelection';

const skill: ResourceView = { resource_id: 'review', version: '3', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '核对来源与条件', native_format_verified: false, files: [{ path: 'references/metrics.md', byte_length: 40 }] } };
const mcp: ResourceView = { resource_id: 'papers', version: '2', updated_at_ms: 1, definition: { kind: 'mcp', name: '论文检索', description: '查找方法对照', transport: 'http', url: 'https://papers.invalid/mcp', command: null, args: [], env: {}, headers: {} } };
const prompt: ResourceView = { resource_id: 'note', version: '1', updated_at_ms: 1, definition: { kind: 'prompt', name: '说明', description: '', body: '保留证据' } };
const pinned: ToolResourceRef = { resource_id: 'review', version: '1', kind: 'skill' };
function Harness({ api, initial = [], disabled = false, onChange = vi.fn() }: { api: ApiClient; initial?: ToolResourceRef[]; disabled?: boolean; onChange?: (refs: ToolResourceRef[]) => void }) {
  const [value, setValue] = useState(initial);
  return <PinnedResourceSelection api={api} value={value} disabled={disabled} onChange={refs => { setValue(refs); onChange(refs); }}/>;
}
function setup(initial: ToolResourceRef[] = [], resources = [skill, mcp, prompt]) {
  const api = new ApiClient('token'); const read = vi.spyOn(api, 'resources').mockResolvedValue({ items: resources }); const change = vi.fn();
  const view = render(<Harness api={api} initial={initial} onChange={change}/>); return { api, read, change, ...view };
}
function list() { return within(screen.getByRole('group', { name: '附加资源列表' })); }

describe('finding exact pinned MCP and Skill versions', () => {
  it('searches the readable metadata, filters type, and finds hidden selections without changing them', async () => {
    const b = setup([pinned, { resource_id: 'papers', version: '2', kind: 'mcp' }]);
    await screen.findByRole('checkbox', { name: /证据复核/ });
    expect(list().getAllByRole('checkbox')).toHaveLength(2); expect(screen.queryByText('说明')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('查找附加资源'), { target: { value: 'METRICS 复核' } });
    expect(list().getAllByRole('checkbox')).toHaveLength(1); expect(list().getByRole('checkbox', { name: /证据复核/ })).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: 'MCP 1' })); expect(list().queryByRole('checkbox')).not.toBeInTheDocument();
    expect(screen.getByText('已选 2 项 · 显示 0 项')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看未显示的 2 项已选资源' }));
    expect(screen.getByLabelText('查找附加资源')).toHaveValue(''); expect(screen.getByRole('button', { name: '全部 2' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('checkbox', { name: '只看已选 2' })).toBeChecked(); expect(list().getAllByRole('checkbox')).toHaveLength(2);
    expect(b.change).not.toHaveBeenCalled();
  });
  it('keeps old versions until an independent replace action and removes only the chosen reference', async () => {
    const b = setup([pinned]); const option = await screen.findByRole('checkbox', { name: /证据复核/ });
    expect(option).toHaveAccessibleDescription('已选 v1，资源库现在是 v3。 改选当前版本');
    const replace = screen.getByRole('button', { name: '改选证据复核当前版本 v3' }); expect(replace.closest('label')).toBeNull();
    fireEvent.click(replace); expect(b.change).toHaveBeenLastCalledWith([{ ...pinned, version: '3' }]); expect(option).toBeChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: '只看已选 1' })); fireEvent.click(option);
    expect(b.change).toHaveBeenLastCalledWith([]); expect(screen.getByText('尚未选择附加资源。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '清除资源筛选' })); expect(screen.getByLabelText('查找附加资源')).toHaveFocus();
    expect(list().getAllByRole('checkbox')).toHaveLength(2);
  });
  it('keeps unread selected references in filtering and permits explicit removal', async () => {
    const unknown: ToolResourceRef = { resource_id: 'old-server', version: '7', kind: 'mcp' };
    const b = setup([pinned, unknown]); await screen.findByRole('checkbox', { name: /证据复核/ });
    fireEvent.click(screen.getByRole('button', { name: 'MCP 2' })); fireEvent.click(screen.getByRole('checkbox', { name: '只看已选 2' }));
    expect(list().getAllByRole('checkbox')).toHaveLength(1); expect(screen.getByText('保留选择 old-server v7；当前列表未读到。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '移除此选择：old-server' })); expect(b.change).toHaveBeenLastCalledWith([pinned]);
    fireEvent.click(screen.getByRole('button', { name: '查看未显示的 1 项已选资源' })); expect(list().getByRole('checkbox', { name: /证据复核/ })).toBeChecked();
  });
  it('refreshes metadata without replacing choices or resetting filters, including read failures', async () => {
    const b = setup([pinned]); await screen.findByRole('checkbox', { name: /证据复核/ });
    fireEvent.change(screen.getByLabelText('查找附加资源'), { target: { value: '复核' } }); fireEvent.click(screen.getByRole('checkbox', { name: '只看已选 1' }));
    b.read.mockRejectedValueOnce(new ApiError('network_error', '读取中断'));
    fireEvent.click(screen.getByRole('button', { name: '刷新资源' })); await screen.findByRole('alert');
    expect(screen.getByRole('checkbox', { name: /证据复核/ })).toBeChecked(); expect(screen.getByLabelText('查找附加资源')).toHaveValue('复核');
    b.read.mockResolvedValue({ items: [{ ...skill, version: '4' }, mcp] });
    fireEvent.click(screen.getByRole('button', { name: '重新读取资源' })); await screen.findByText('已选 v1，资源库现在是 v4。');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument(); expect(screen.getByRole('checkbox', { name: '只看已选 1' })).toBeChecked(); expect(b.change).not.toHaveBeenCalled();
  });
  it('limits additions to 32 without preventing users from finding or removing selected entries', async () => {
    const resources = Array.from({ length: 33 }, (_, index) => ({ ...mcp, resource_id: `server-${index}`, definition: { ...mcp.definition, name: `服务 ${index}` } }));
    const initial = resources.slice(0, 32).map(item => ({ resource_id: item.resource_id, version: item.version, kind: 'mcp' as const }));
    const b = setup(initial, resources); await screen.findByRole('checkbox', { name: /服务 32/ });
    expect(list().getByRole('checkbox', { name: /服务 32/ })).toBeDisabled(); expect(list().getByRole('checkbox', { name: /服务 0 / })).toBeEnabled();
    fireEvent.click(list().getByRole('checkbox', { name: /服务 0 / })); expect(list().getByRole('checkbox', { name: /服务 32/ })).toBeEnabled();
    fireEvent.click(list().getByRole('checkbox', { name: /服务 32/ })); expect(b.change.mock.lastCall![0]).toHaveLength(32); expect(b.change.mock.lastCall![0].some((ref: ToolResourceRef) => ref.resource_id === 'server-0')).toBe(false);
  });
  it('does not submit a parent form when searching with Enter or pressing filter/clear actions', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'resources').mockResolvedValue({ items: [skill, mcp] }); const submit = vi.fn(event => event.preventDefault()); const user = userEvent.setup();
    render(<form onSubmit={submit}><Harness api={api}/><button type="submit">保存</button></form>);
    await screen.findByRole('checkbox', { name: /证据复核/ }); await user.type(screen.getByLabelText('查找附加资源'), '复核{Enter}');
    await user.click(screen.getByRole('button', { name: '清空资源搜索' })); expect(screen.getByLabelText('查找附加资源')).toHaveFocus();
    await user.click(screen.getByRole('button', { name: 'Skills 1' })); expect(submit).not.toHaveBeenCalled();
  });
  it('does not show metadata or accept late results from another API client', async () => {
    const first = new ApiClient('first'); const next = new ApiClient('next');
    let resolve!: (value: { items: ResourceView[] }) => void; vi.spyOn(first, 'resources').mockReturnValue(new Promise(yes => { resolve = yes; })); vi.spyOn(next, 'resources').mockResolvedValue({ items: [mcp] });
    const b = render(<Harness api={first} initial={[pinned]}/>); b.rerender(<Harness api={next} initial={[pinned]}/>);
    await screen.findByRole('checkbox', { name: /论文检索/ }); await act(async () => { resolve({ items: [skill] }); });
    expect(list().queryByRole('checkbox', { name: /证据复核/ })).not.toBeInTheDocument(); expect(screen.getByText(/保留选择 review v1/)).toBeVisible();
  });
  it('keeps selections disabled together with the parent editor while the controls remain readable', async () => {
    const b = setup([pinned]); await screen.findByRole('checkbox', { name: /证据复核/ }); b.rerender(<Harness api={b.api} initial={[pinned]} disabled onChange={b.change}/>);
    expect(screen.getByLabelText('查找附加资源')).toBeDisabled(); expect(screen.getByRole('button', { name: 'MCP 1' })).toBeDisabled(); expect(list().getByRole('checkbox', { name: /证据复核/ })).toBeDisabled();
    expect(screen.getByRole('button', { name: '改选证据复核当前版本 v3' })).toBeDisabled(); expect(b.change).not.toHaveBeenCalled();
  });
});
