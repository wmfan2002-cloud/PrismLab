import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project } from '../test/chatFixtures';
import { definition, plan, template } from '../test/customizationFixtures';
import { task } from '../test/fixtures';
import type { PlanView } from './types';
import CustomizationWorkbench from './CustomizationWorkbench';
import TemplateEditor, { CopyTemplateDialog } from './TemplateEditor';
import PlanEditor from './PlanEditor';
import { selectAgent } from '../test/agentSelect';

function backend() {
  const api = new ApiClient('key'); const state = { templates: [template()], plans: [] as PlanView[] };
  const snapshot = project({ project_id: 'p', mode: 'fine' }); const directory = instances.map(item => ({ ...item, availability: 'available' as const }));
  vi.spyOn(api, 'templates').mockImplementation(async () => ({ items: state.templates })); vi.spyOn(api, 'plans').mockImplementation(async () => ({ items: state.plans })); vi.spyOn(api, 'project').mockResolvedValue(snapshot); vi.spyOn(api, 'instances').mockResolvedValue({ items: directory });
  vi.spyOn(api, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } });
  vi.spyOn(ApiClient.prototype, 'task').mockImplementation(async id => task({ id, project_id: 'p' }));
  const createTemplate = vi.spyOn(api, 'createTemplate').mockImplementation(async body => { const next = template({ template_id: body.template_id, definition: body.definition }); state.templates.push(next); return next; });
  const updateTemplate = vi.spyOn(api, 'updateTemplate').mockImplementation(async (id, body) => template({ template_id: id, version: String(BigInt(body.expected_version) + 1n), definition: body.definition }));
  const copyTemplate = vi.spyOn(api, 'copyTemplate').mockImplementation(async (_id, body) => template({ template_id: body.new_template_id, definition: { ...definition(), name: body.name }, copied_from: { template_id: 'template-evidence', version: body.expected_version } }));
  const readTemplate = vi.spyOn(api, 'template').mockResolvedValue(template({ version: '8' }));
  const createPlan = vi.spyOn(api, 'createPlan').mockImplementation(async (_project, body) => { const next = plan({ plan_id: body.plan_id, definition: body.definition, role_bindings: body.role_bindings, template_ref: body.template_ref }); state.plans.push(next); return next; });
  const updatePlan = vi.spyOn(api, 'updatePlan').mockImplementation(async (_project, id, body) => { const next = plan({ plan_id: id, version: String(BigInt(body.expected_version) + 1n), definition: body.definition, role_bindings: body.role_bindings }); state.plans = state.plans.map(item => item.plan_id === id ? next : item); return next; });
  const materialize = vi.spyOn(api, 'materializePlan').mockImplementation(async (_project, id) => { const next = state.plans.find(item => item.plan_id === id) ?? plan({ plan_id: id }); const generated: PlanView = { ...next, version: String(BigInt(next.version) + 1n), state: 'materialized', tasks: next.definition.steps.map(step => ({ step_id: step.step_id, task_id: `task-${step.step_id}` })) }; state.plans = state.plans.map(item => item.plan_id === id ? generated : item); return generated; });
  const readPlan = vi.spyOn(api, 'plan').mockResolvedValue(plan({ version: '8' }));
  const dispatch = vi.spyOn(api, 'dispatchTask'); const authorize = vi.spyOn(api, 'authorize');
  const onSaved = vi.fn(); const connection = { connected: true, authenticationRequired: false, onRefresh: vi.fn(async () => undefined), onReconnect: vi.fn() }; const onFailure = vi.fn();
  return { api, state, snapshot, directory, createTemplate, updateTemplate, copyTemplate, readTemplate, createPlan, updatePlan, materialize, readPlan, dispatch, authorize, onSaved, onFailure, connection };
}
function usePlan(b: ReturnType<typeof backend>, initial?: PlanView) { render(<PlanEditor api={b.api} project={b.snapshot} instances={b.directory} source={initial ? undefined : template()} initial={initial} onSaved={b.onSaved} onClose={vi.fn()} onFailure={b.onFailure} {...b.connection}/>); }
function mapping() { fireEvent.click(screen.getByRole('button', { name: '下一步：映射实例' })); selectAgent('证据研究的执行实例', 'claude-one'); }

describe('templates and Project task plans', () => {
  it('starts an ordinary blank plan without requiring a template or fixed workflow', async () => {
    const b = backend(); b.state.templates = [];
    render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={vi.fn()} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '创建计划' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '创建计划' }));
    expect(screen.getByLabelText('名称')).toHaveValue('');
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: '补充验证' } });
    fireEvent.change(screen.getByLabelText('步骤目标'), { target: { value: '核对缺失对照' } });
    fireEvent.change(screen.getByLabelText('工作范围'), { target: { value: '只运行约定对照' } });
    fireEvent.change(screen.getByLabelText(/交付内容/), { target: { value: '原始记录' } });
    fireEvent.change(screen.getByLabelText(/完成标准/), { target: { value: '与原结果口径一致' } });
    fireEvent.click(screen.getByRole('button', { name: '保存计划草稿' }));
    await waitFor(() => expect(b.createPlan).toHaveBeenCalledOnce());
    expect(b.createPlan.mock.calls[0][1]).toMatchObject({ template_ref: null, role_bindings: {}, definition: { name: '补充验证' } });
    expect(b.createPlan.mock.calls[0][1].definition.steps).toHaveLength(1);
    expect(b.materialize).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled();
  });
  it('keeps an empty library useful and creates a global template without Project identity or execution', async () => {
    const b = backend(); b.state.templates = []; const onOpenTask = vi.fn(); render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={onOpenTask} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    fireEvent.click(await screen.findByRole('button', { name: '创建第一个模板' })); fireEvent.change(screen.getByLabelText('名称'), { target: { value: '自由计划' } }); fireEvent.change(screen.getByLabelText('步骤目标'), { target: { value: '调查一个问题' } }); fireEvent.change(screen.getByLabelText('工作范围'), { target: { value: '只分析已有数据' } }); fireEvent.change(screen.getByLabelText(/交付内容/), { target: { value: '报告' } }); fireEvent.change(screen.getByLabelText(/完成标准/), { target: { value: '可核查' } }); fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '创建模板' }));
    expect(await screen.findByText(/模板“自由计划” v1 已保存/)).toBeVisible(); const body = b.createTemplate.mock.calls[0][0]; expect(body).toMatchObject({ copied_from: null, definition: { name: '自由计划' } }); expect(body).not.toHaveProperty('role_bindings'); expect(b.createPlan).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled(); expect(b.dispatch).not.toHaveBeenCalled();
  });
  it('copies a readonly starting template before editing and appends a new version', async () => {
    const b = backend(); b.state.templates = [template({ builtin: true })]; render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={vi.fn()} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    await screen.findByText('内置起点 · v1'); expect(screen.queryByRole('button', { name: '编辑模板' })).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '复制模板' })); fireEvent.change(screen.getByLabelText('新模板名称'), { target: { value: '自己的工作安排' } }); fireEvent.click(screen.getByRole('button', { name: '复制并编辑' }));
    await screen.findByRole('dialog', { name: '编辑可复用模板' }); expect(screen.getByLabelText('名称')).toHaveValue('自己的工作安排'); fireEvent.change(screen.getByLabelText('用途说明'), { target: { value: '本人的证据标准' } }); fireEvent.click(screen.getByRole('button', { name: '保存新模板版本' }));
    await waitFor(() => expect(b.updateTemplate).toHaveBeenCalledOnce()); expect(b.copyTemplate.mock.calls[0][1]).toMatchObject({ expected_version: '1', name: '自己的工作安排' }); expect(b.updateTemplate.mock.calls[0][0]).toBe(b.copyTemplate.mock.calls[0][1].new_template_id); expect(b.updateTemplate.mock.calls[0][1]).toMatchObject({ expected_version: '1', definition: { description: '本人的证据标准' } });
  });
  it('exposes the full latest definition at a version conflict before preserving current edits on that base', async () => {
    const b = backend(); b.updateTemplate.mockRejectedValueOnce(new ApiError('version_conflict', '模板已改变', 409)); const latest = definition(); latest.roles[0].instructions = '新的角色规则'; latest.steps[0].requirements.acceptance_criteria = ['最新完成标准']; b.readTemplate.mockResolvedValue(template({ version: '8', definition: latest }));
    render(<TemplateEditor api={b.api} initial={template()} onSaved={b.onSaved} onClose={vi.fn()} onFailure={b.onFailure} {...b.connection}/>); fireEvent.change(screen.getByLabelText('步骤目标'), { target: { value: '我的未保存目标' } }); fireEvent.click(screen.getByRole('button', { name: '保存新模板版本' })); await screen.findByRole('alert'); fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' }));
    const heading = await screen.findByRole('heading', { name: /最新模板 v8/ }); const review = within(heading.parentElement!); expect(review.getByText('新的角色规则')).toBeVisible(); fireEvent.click(review.getByText('整理材料', { selector: 'summary' })); expect(review.getByText('最新完成标准')).toBeVisible(); expect(review.getByText(/必须由用户作正式验收决定/)).toBeVisible(); expect(screen.getByRole('button', { name: '保存新模板版本' })).toBeDisabled();
    fireEvent.click(review.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText('步骤目标')).toHaveValue('我的未保存目标'); fireEvent.click(screen.getByRole('button', { name: '保存新模板版本' })); await waitFor(() => expect(b.updateTemplate).toHaveBeenCalledTimes(2)); expect(b.updateTemplate.mock.calls[1][1].expected_version).toBe('8');
  });
  it('uses a template, edits the Project plan, maps roles, creates ordinary tasks, and links to the original controls', async () => {
    const b = backend(); const openTask = vi.fn(); const changed = vi.fn(async () => undefined); render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={openTask} onTasksChanged={changed} onFailure={b.onFailure} {...b.connection}/>);
    fireEvent.click(await screen.findByRole('button', { name: '在此项目使用' })); fireEvent.change(screen.getByLabelText('名称'), { target: { value: '本项目的研究计划' } }); fireEvent.change(screen.getByLabelText('步骤目标'), { target: { value: '此项目特有目标' } }); mapping(); expect(screen.getByText(/不会从其他项目复制权限或会话/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '创建 2 项任务' }));
    expect(await screen.findByRole('dialog', { name: '本项目的研究计划' })).toBeVisible(); expect(b.createPlan.mock.calls[0]).toMatchObject(['p', { template_ref: { template_id: 'template-evidence', version: '1' }, role_bindings: { research: 'claude-one' }, definition: { name: '本项目的研究计划' } }]); expect(b.materialize.mock.calls[0][1]).toBe(b.createPlan.mock.calls[0][1].plan_id); expect(b.materialize.mock.calls[0][2]).toMatchObject({ expected_version: '1' }); expect(b.updateTemplate).not.toHaveBeenCalled(); expect(b.dispatch).not.toHaveBeenCalled(); expect(b.authorize).not.toHaveBeenCalled(); expect(changed).toHaveBeenCalledOnce();
    fireEvent.click(screen.getAllByRole('button', { name: /^打开任务 · / })[0]); expect(openTask).toHaveBeenCalledWith('task-collect');
  });
  it('preserves both fixed command identities when materialization is uncertain and never re-creates the saved plan', async () => {
    const b = backend(); b.materialize.mockRejectedValueOnce(new ApiError('network_error', '生成结果未知')); usePlan(b); mapping(); fireEvent.click(screen.getByRole('button', { name: '创建 2 项任务' })); await screen.findByRole('alert');
    expect(screen.getByLabelText('证据研究的执行实例')).toBeDisabled(); expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled(); expect(b.createPlan).toHaveBeenCalledOnce(); const first = b.materialize.mock.calls[0]; fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.onSaved).toHaveBeenCalledOnce()); expect(b.materialize.mock.calls[1]).toEqual(first); expect(b.createPlan).toHaveBeenCalledOnce();
  });
  it('replays a lost plan-save result before materializing with its original identities', async () => {
    const b = backend(); b.createPlan.mockRejectedValueOnce(new ApiError('network_error', '保存结果未知')); usePlan(b); mapping(); fireEvent.click(screen.getByRole('button', { name: '创建 2 项任务' })); await screen.findByRole('alert'); const first = b.createPlan.mock.calls[0]; fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.onSaved).toHaveBeenCalled()); expect(b.createPlan.mock.calls[1]).toEqual(first); expect(b.materialize).toHaveBeenCalledOnce();
  });
  it('saves an unmapped draft but blocks task generation until every role maps to a current instance', async () => {
    const b = backend(); usePlan(b); fireEvent.click(screen.getByRole('button', { name: '下一步：映射实例' })); fireEvent.click(screen.getByRole('button', { name: '创建 2 项任务' })); expect(screen.getByRole('alert')).toHaveTextContent('每个角色'); expect(screen.getByRole('combobox', { name: '证据研究的执行实例' })).toHaveFocus(); expect(screen.getByRole('combobox', { name: '证据研究的执行实例' })).toHaveAttribute('aria-invalid', 'true'); expect(screen.getByRole('combobox', { name: '证据研究的执行实例' })).toHaveAttribute('data-unmapped', 'true'); expect(b.createPlan).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '保存计划草稿' })); await waitFor(() => expect(b.onSaved).toHaveBeenCalled()); expect(b.createPlan.mock.calls[0][1].role_bindings).toEqual({}); expect(b.materialize).not.toHaveBeenCalled();
  });
  it('updates a draft after a full version/binding review and never edits an already materialized Plan', async () => {
    const b = backend(); b.updatePlan.mockRejectedValueOnce(new ApiError('version_conflict', '计划已变化', 409)); b.readPlan.mockResolvedValue(plan({ version: '9', state: 'materialized', tasks: [{ step_id: 'collect', task_id: 'existing' }] })); usePlan(b, plan()); fireEvent.click(screen.getByRole('button', { name: '保存计划草稿' })); await screen.findByRole('alert'); fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); fireEvent.click(await screen.findByRole('button', { name: '查看已生成的任务' })); expect(b.onSaved).toHaveBeenCalledWith(expect.objectContaining({ state: 'materialized', version: '9' })); expect(b.updatePlan).toHaveBeenCalledOnce(); expect(b.materialize).not.toHaveBeenCalled();
  });
  it('shows real selection limitations next to a Project mapping and preserves unknown inventory', async () => {
    const b = backend(); usePlan(b); fireEvent.click(screen.getByRole('button', { name: '下一步：映射实例' })); selectAgent('证据研究的执行实例', 'codex-one'); expect(screen.getByText(/工具子集选择不受当前实例/)).toBeVisible(); expect(await screen.findByText(/^沿用默认模型，最终模型未知/)).toBeVisible(); expect(b.dispatch).not.toHaveBeenCalled();
  });
  it('keeps a successful role capability result when another role fails, then retries through the same mapping', async () => {
    const b = backend(); const source = definition(); source.roles.push({ role_id: 'reviewer', label: '独立审查', instructions: '' }); source.steps[1].role_id = 'reviewer';
    const read = vi.mocked(b.api.nativeProfile); const good = await read('p', 'claude-one'); read.mockImplementation(async (_p, id) => { if (id === 'codex-one') throw new ApiError('profile_unavailable', '无法读取该实例', 503); return good; });
    usePlan(b, plan({ definition: source, role_bindings: { research: 'claude-one', reviewer: 'codex-one' } })); fireEvent.click(screen.getByRole('button', { name: '下一步：映射实例' }));
    expect(await screen.findByText('实例能力读取失败，请重试。')).toBeVisible(); expect(screen.getByText(/原生配置来源已登记/)).toBeVisible();
    expect(screen.queryByText(/正在读取实例能力/)).not.toBeInTheDocument(); read.mockResolvedValue(good); fireEvent.click(screen.getByRole('button', { name: '重试读取能力' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: '重试读取能力' })).not.toBeInTheDocument()); expect(screen.getAllByText(/原生配置来源已登记/)).toHaveLength(2);
  });
  it('takes plan validation directly to the incomplete step without saving or clearing other edits', () => {
    const b = backend(); const value = definition(); value.steps[1].requirements.goal = ''; usePlan(b, plan({ definition: value }));
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: '保留的计划名' } }); fireEvent.click(screen.getByRole('button', { name: '下一步：映射实例' }));
    expect(screen.getByLabelText('步骤目标')).toHaveFocus(); expect(screen.getByLabelText('步骤目标')).toHaveValue(''); expect(screen.getByLabelText('名称')).toHaveValue('保留的计划名'); expect(b.updatePlan).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('步骤目标'), { target: { value: '补上第二步目标' } }); expect(screen.getByLabelText('步骤目标')).toHaveFocus(); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('filters existing plans and searches template steps without changing or executing them', async () => {
    const b = backend(); b.state.plans = [plan(), plan({ plan_id: 'generated', state: 'materialized', definition: { ...definition(), name: '已生成的实验计划' } })];
    render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={vi.fn()} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    fireEvent.click(await screen.findByRole('button', { name: '草稿' })); await screen.findByRole('button', { name: /继续编辑/ });
    expect(screen.queryByRole('heading', { name: '已生成的实验计划' })).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole('textbox', { name: '搜索计划与模板' }), { target: { value: '没有对应工作' } }); expect(screen.queryByRole('button', { name: '在此项目使用' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '清空计划搜索' })); expect(screen.getByRole('button', { name: '在此项目使用' })).toBeVisible(); expect(b.createPlan).not.toHaveBeenCalled(); expect(b.dispatch).not.toHaveBeenCalled();
  });
  it('does not claim an empty plan library on a failed first read and recovers through refresh', async () => {
    const b = backend(); vi.mocked(b.api.plans).mockRejectedValueOnce(new ApiError('offline', '计划读取失败'));
    render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={vi.fn()} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    await screen.findByRole('alert'); expect(screen.getByText('计划尚未读到，请恢复连接后刷新。')).toBeVisible(); expect(screen.queryByText(/从空白计划开始/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '刷新模板与计划' })); await waitFor(() => expect(screen.getByRole('button', { name: '创建计划' })).toBeEnabled()); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('keeps a saved draft newer than an overlapping library response', async () => {
    const b = backend(); b.state.plans = [plan()]; const props = { api: b.api, projectId: 'p', onOpenTask: vi.fn(), onTasksChanged: vi.fn(async () => undefined), onFailure: b.onFailure, ...b.connection };
    render(<CustomizationWorkbench {...props}/>); await screen.findByRole('button', { name: /继续编辑/ });
    let resolve!: (value: { items: PlanView[] }) => void; vi.mocked(b.api.plans).mockReturnValueOnce(new Promise(done => { resolve = done; }));
    fireEvent.click(screen.getByRole('button', { name: '刷新模板与计划' }));
    fireEvent.click(screen.getByRole('button', { name: /继续编辑/ }));
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: '新保存的计划名称' } }); fireEvent.click(screen.getByRole('button', { name: '保存计划草稿' }));
    await screen.findByRole('heading', { name: '新保存的计划名称' }); await act(async () => resolve({ items: [plan()] })); expect(screen.getByRole('heading', { name: '新保存的计划名称' })).toBeVisible();
  });
  it('clears the old plan context when this component is reused for another Project', async () => {
    const b = backend(); b.state.plans = [plan({ definition: { ...definition(), name: '原项目的计划' } })];
    const props = { api: b.api, projectId: 'p', onOpenTask: vi.fn(), onTasksChanged: vi.fn(async () => undefined), onFailure: b.onFailure, ...b.connection };
    const { rerender } = render(<CustomizationWorkbench {...props}/>); await screen.findByRole('heading', { name: '原项目的计划' });
    vi.mocked(b.api.plans).mockReturnValue(new Promise(() => {})); rerender(<CustomizationWorkbench {...props} projectId="q"/>);
    expect(screen.queryByRole('heading', { name: '原项目的计划' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '创建计划' })).toBeDisabled();
  });
  it('opens real task progress for an existing generated plan and returns to its list', async () => {
    const b = backend(); b.state.plans = [plan({ state: 'materialized', tasks: [{ step_id: 'collect', task_id: 'already-created' }] })];
    render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={vi.fn()} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    fireEvent.click(await screen.findByRole('button', { name: /查看任务进展/ })); const dialog = screen.getByRole('dialog'); await within(dialog).findByText('待批准');
    fireEvent.click(within(dialog).getByRole('button', { name: '返回计划列表' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(b.createPlan).not.toHaveBeenCalled();
  });
  it('reveals a renamed and generated draft in its new state and returns focus to that plan', async () => {
    const b = backend(); b.state.plans = [plan()];
    render(<CustomizationWorkbench api={b.api} projectId="p" onOpenTask={vi.fn()} onTasksChanged={vi.fn(async () => undefined)} onFailure={b.onFailure} {...b.connection}/>);
    await screen.findByRole('button', { name: /继续编辑/ }); fireEvent.change(screen.getByRole('textbox', { name: '搜索计划与模板' }), { target: { value: b.state.plans[0].definition.name } });
    fireEvent.click(screen.getByRole('button', { name: '草稿' })); fireEvent.click(screen.getByRole('button', { name: /继续编辑/ }));
    fireEvent.change(screen.getByLabelText('名称'), { target: { value: '生成后的新名称' } }); mapping(); fireEvent.click(screen.getByRole('button', { name: '创建 2 项任务' }));
    const dialog = await screen.findByRole('dialog', { name: '生成后的新名称' }); fireEvent.click(within(dialog).getByRole('button', { name: '返回计划列表' }));
    expect(screen.getByRole('heading', { name: '生成后的新名称' })).toBeVisible(); expect(screen.getByRole('textbox', { name: '搜索计划与模板' })).toHaveValue('');
    expect(screen.getByRole('button', { name: '已生成任务' })).toHaveAttribute('aria-pressed', 'true'); expect(screen.getByRole('button', { name: /查看任务进展/ })).toHaveFocus();
    expect(b.createPlan).not.toHaveBeenCalled(); expect(b.materialize).toHaveBeenCalledOnce();
  });
  it('reconnects a frozen template request without discarding its name', async () => {
    const b = backend(); b.copyTemplate.mockRejectedValueOnce(new ApiError('network_error', 'lost')); const renderDialog = (connected: boolean) => <CopyTemplateDialog api={b.api} source={template()} onClose={vi.fn()} onSaved={b.onSaved} onFailure={b.onFailure} {...b.connection} connected={connected} authenticationRequired/>;
    const view = render(renderDialog(true)); fireEvent.change(screen.getByLabelText('新模板名称'), { target: { value: '保留副本名' } }); fireEvent.click(screen.getByRole('button', { name: '复制并编辑' })); await screen.findByRole('alert'); view.rerender(renderDialog(false)); fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'renewed-key' } }); fireEvent.click(screen.getByRole('button', { name: '重新连接' })); expect(b.connection.onReconnect).toHaveBeenCalledWith('renewed-key'); expect(screen.getByLabelText('新模板名称')).toHaveValue('保留副本名'); view.rerender(renderDialog(true)); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(b.onSaved).toHaveBeenCalled()); expect(b.copyTemplate.mock.calls[1]).toEqual(b.copyTemplate.mock.calls[0]);
  });
});
