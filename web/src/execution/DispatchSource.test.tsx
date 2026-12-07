import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import TaskExecution from '../TaskExecution';
import { ApiClient, ApiError, type TaskDetail } from '../api';
import { instances, project, catalogLaunchView, runtimeOption } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import { selectAgent } from '../test/agentSelect';
import { authorization, governedTask, preview } from './testSupport';
import type { AgentInstance, NativeProfileState } from '../chat/types';
import { customization, executionPreview } from '../test/customizationFixtures';

const profile: NativeProfileState = { configured: false, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } };
function setup(current: TaskDetail = governedTask(), availableInstances: AgentInstance[] = instances) {
  const api = new ApiClient('key'); vi.spyOn(api, 'forProject').mockReturnValue(api);
  const directory = vi.spyOn(api, 'instances').mockResolvedValue({ items: availableInstances });
  vi.spyOn(api, 'project').mockResolvedValue(project({ mode: 'automatic', authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 0 } }));
  const readProfile = vi.spyOn(api, 'nativeProfile').mockResolvedValue(profile);
  vi.spyOn(api, 'previewNativeProfile').mockImplementation(async (_project, _instance, selection) => ({ runtime: selection.runtime, source_root: 'D:\\native', private_native_root: 'D:\\private', files: [], notes: [], capabilities: profile.capabilities }));
  const savedInstance = { ...instances[0], version: '2', availability: 'available' as const };
  const saveSource = vi.spyOn(api, 'saveNativeProfile').mockResolvedValue(savedInstance);
  const readPreview = vi.spyOn(api, 'dispatchRulePreview').mockResolvedValue(preview());
  const readConfiguration = vi.spyOn(api, 'executionPreview').mockResolvedValue(executionPreview());
  const dispatch = vi.spyOn(api, 'dispatchByRule'); const legacy = vi.spyOn(api, 'dispatchTask');
  render(<TaskExecution api={api} projectId="p" task={current} connected onSaved={vi.fn()} onFailure={vi.fn()}/>);
  fireEvent.click(screen.getByRole('button', { name: '派发当前修订' }));
  return { api, directory, readProfile, saveSource, savedInstance, readPreview, readConfiguration, dispatch, legacy };
}
async function choose(id = 'codex-one') {
  const explicit = screen.queryByLabelText('本次指定助手'); if (explicit) fireEvent.click(explicit);
  await waitFor(() => selectAgent('本次协作助手', id));
  fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '保留派发草稿' } });
}
async function source() {
  await waitFor(() => expect(screen.getByRole('button', { name: '查看配置来源' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: '查看配置来源' }));
  await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
}

describe('dispatch instance source confirmation', () => {
  it('saves the selected instance source and clears the previous dispatch preview without starting work', async () => {
    const { saveSource, directory, savedInstance, readProfile, readPreview, dispatch } = setup(); await choose();
    await screen.findByRole('region', { name: '本次派发预览' }); await source();
    directory.mockResolvedValue({ items: [savedInstance, instances[1]] }); readProfile.mockResolvedValue({ ...profile, configured: true });
    const readsBeforeReturn = readPreview.mock.calls.length;
    let resolveFresh!: (value: ReturnType<typeof preview>) => void; readPreview.mockImplementationOnce(() => new Promise(done => { resolveFresh = done; }));
    fireEvent.click(screen.getByRole('button', { name: '使用本机配置' })); await screen.findByRole('dialog', { name: '预览并派发当前修订' });
    expect(saveSource.mock.calls[0]).toEqual(['p', 'codex-one', expect.objectContaining({ expected_version: '1', selection: { runtime: 'codex', source: { kind: 'direct_local' } }, consent: { copy_configuration: false, copy_file_credentials: false } })]);
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留派发草稿'); expect(screen.getByRole('combobox', { name: '本次协作助手' })).toHaveAttribute('data-value', 'codex-one');
    expect(screen.queryByRole('region', { name: '本次派发预览' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '批准本次选择并派发' })).toBeDisabled();
    expect(readPreview).toHaveBeenCalledTimes(readsBeforeReturn + 1); expect(dispatch).not.toHaveBeenCalled();
    await act(async () => resolveFresh(preview())); await screen.findByRole('region', { name: '本次派发预览' }); expect(dispatch).not.toHaveBeenCalled();
  });
  it('keeps rule dispatch selected while configuring the exact candidate and returns focus after removing its stale preview', async () => {
    const { readProfile, dispatch } = setup(); await screen.findByRole('region', { name: '本次派发预览' });
    fireEvent.change(screen.getByLabelText('派发说明'), { target: { value: '按获准规则核对' } });
    fireEvent.click(await screen.findByRole('button', { name: '查看配置来源 · 审查实例' })); await screen.findByRole('dialog', { name: '审查实例 · 配置来源' });
    expect(readProfile).toHaveBeenCalledWith('p', 'claude-one'); fireEvent.click(screen.getByRole('button', { name: '返回' }));
    expect(screen.getByLabelText('按任务规则')).toBeChecked(); expect(screen.getByLabelText('派发说明')).toHaveValue('按获准规则核对');
    await waitFor(() => expect(screen.getByRole('button', { name: '重新核对' })).toHaveFocus()); expect(dispatch).not.toHaveBeenCalled();
  });
  it('keeps source-save failures with the same command and returns only after its outcome is known', async () => {
    const { saveSource, dispatch } = setup(); saveSource.mockRejectedValueOnce(new ApiError('network_error', '保存结果未知')); await choose(); await source();
    fireEvent.click(screen.getByRole('button', { name: '使用本机配置' })); await screen.findByRole('alert');
    expect(screen.getByRole('button', { name: '返回' })).toBeDisabled(); expect(screen.queryByRole('dialog', { name: '预览并派发当前修订' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByRole('dialog', { name: '预览并派发当前修订' });
    expect(saveSource.mock.calls[1]).toEqual(saveSource.mock.calls[0]); expect(screen.getByLabelText('派发说明')).toHaveValue('保留派发草稿'); expect(dispatch).not.toHaveBeenCalled();
  });
  it('shows a recoverable explanation if the standalone host cannot open channels and retains the source draft', async () => {
    setup(); await choose(); await source(); fireEvent.click(screen.getByRole('button', { name: '其他配置来源' })); fireEvent.click(screen.getByRole('radio', { name: /复制本机配置/ }));
    fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\retained' } }); fireEvent.click(screen.getByRole('button', { name: '管理渠道' }));
    expect(screen.getByRole('alert')).toHaveTextContent('当前派发与来源配置已保留'); expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\retained');
  });
  it('lets an unavailable catalog instance be selected for setup while keeping ordinary dispatch blocked', async () => {
    const catalog = { ...instances[0], instance_id: 'catalog', runtime: 'opencode', label: '目录助手', availability: 'missing' as const, detail: '未安装' };
    const { api, legacy } = setup(task({ execution_actions: ['dispatch'] }), [...instances, catalog]);
    vi.spyOn(api, 'instanceLaunch').mockResolvedValue(catalogLaunchView(catalog, runtimeOption({ runtime: 'opencode', display_name: 'OpenCode', detection: { status: 'missing', count: 0, version: null, version_source: null, code: null, reason: '未安装' } }), false));
    await choose('catalog'); fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    const dialog = await screen.findByRole('dialog', { name: '目录助手 · 启动确认' }); expect(dialog).toBeVisible(); expect(within(dialog).getByRole('button', { name: '查看安装指引' })).toBeVisible();
    expect(within(dialog).getByRole('button', { name: '确认启动程序' })).toBeDisabled(); fireEvent.click(within(dialog).getByRole('button', { name: '返回' }));
    expect(screen.getByLabelText('派发说明')).toHaveValue('保留派发草稿'); expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeDisabled(); expect(legacy).not.toHaveBeenCalled();
    expect(screen.getByText('方法对比报告')).not.toBeVisible(); fireEvent.click(screen.getByText('本次要求与完成标准', { selector: 'summary' })); expect(screen.getByText('方法对比报告')).toBeVisible();
  });
  it('re-reads a plan dispatch snapshot after source changes and waits for the fresh configuration', async () => {
    const { directory, readProfile, readConfiguration, savedInstance } = setup(task({ execution_actions: ['dispatch'], customization: customization() }));
    await choose(); await waitFor(() => expect(readConfiguration).toHaveBeenCalled()); await source();
    directory.mockResolvedValue({ items: [savedInstance] }); readProfile.mockResolvedValue({ ...profile, configured: true });
    readConfiguration.mockResolvedValue(executionPreview({ expected_configuration: { instance_version: '2', mode: 'automatic' } }));
    fireEvent.click(screen.getByRole('button', { name: '使用本机配置' })); await screen.findByRole('dialog', { name: '派发当前修订' });
    await waitFor(() => expect(screen.getByRole('button', { name: '批准并派发当前修订' })).toBeEnabled());
    expect(readConfiguration.mock.calls.length).toBeGreaterThan(1); expect(screen.getByLabelText('派发说明')).toHaveValue('保留派发草稿');
  });
  it('returns keyboard focus after a slow directory refresh rather than losing it on the temporarily disabled source action', async () => {
    const { directory } = setup(task({ execution_actions: ['dispatch'] })); await choose();
    const opener = screen.getByRole('button', { name: '查看配置来源' }); opener.focus(); await source();
    let resolve!: (value: { items: AgentInstance[] }) => void; directory.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(opener).toBeDisabled();
    resolve({ items: instances }); await waitFor(() => expect(opener).toHaveFocus()); expect(screen.getByLabelText('派发说明')).toHaveValue('保留派发草稿');
  });
  it('ignores a preview requested before source setup after a newer configuration has returned', async () => {
    const { readConfiguration, directory, savedInstance, readProfile } = setup(task({ execution_actions: ['dispatch'], customization: customization() }));
    let resolve!: (value: ReturnType<typeof executionPreview>) => void; readConfiguration.mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    await waitFor(() => expect(readConfiguration).toHaveBeenCalledOnce()); await source();
    directory.mockResolvedValue({ items: [savedInstance] }); readProfile.mockResolvedValue({ ...profile, configured: true }); readConfiguration.mockResolvedValue(executionPreview({ expected_configuration: { instance_version: '2', mode: 'automatic' } }));
    fireEvent.click(screen.getByRole('button', { name: '返回' })); await screen.findByText(/实例 v2 · 自动模式/);
    await act(async () => resolve(executionPreview({ expected_configuration: { instance_version: '1', mode: 'automatic' } })));
    expect(screen.getByText(/实例 v2 · 自动模式/)).toBeVisible(); expect(screen.queryByText(/实例 v1 · 自动模式/)).not.toBeInTheDocument();
  });
  it('does not allow source changes to bypass an outstanding frozen authorization', async () => {
    setup(governedTask({ governed_authorizations: [authorization()] })); await choose(); expect(screen.getByRole('button', { name: '查看配置来源' })).toBeDisabled();
  });
});
