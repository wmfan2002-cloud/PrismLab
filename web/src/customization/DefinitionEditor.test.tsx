import { useState } from 'react';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import DefinitionEditor from './DefinitionEditor';
import { definitionIssues } from './definition';
import { definition } from '../test/customizationFixtures';
import type { Definition } from './types';

function Editor({ initial = definition(), api }: { initial?: Definition; api?: ApiClient }) { const [value, setValue] = useState(initial); return <><DefinitionEditor value={value} onChange={setValue} disabled={false} api={api}/><output data-testid="definition">{JSON.stringify(value)}</output></>; }
const current = () => JSON.parse(screen.getByTestId('definition').textContent!) as Definition;
describe('definition editing', () => {
  it('keeps pinned resources with their own step while filtering and changing the selected step', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'resources').mockResolvedValue({ items: [{ resource_id: 'review', version: '5', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '核对来源', files: [{ path: 'SKILL.md', byte_length: 12 }], native_format_verified: false } }] });
    render(<Editor api={api}/>); fireEvent.click(screen.getByText('模型、工具与单次运行上限'));
    fireEvent.change(screen.getByLabelText('工具选择'), { target: { value: 'inherit_plus_pinned' } });
    fireEvent.click(await screen.findByRole('checkbox', { name: /证据复核/ }));
    fireEvent.change(screen.getByLabelText('查找附加资源'), { target: { value: '没有匹配' } });
    expect(current().steps[0].execution.tools).toEqual({ kind: 'inherit_plus_pinned', resources: [{ resource_id: 'review', kind: 'skill', version: '5' }] });
    fireEvent.click(within(screen.getByRole('navigation', { name: '计划步骤' })).getByRole('button', { name: /比较方法/ }));
    expect(screen.queryByLabelText('查找附加资源')).not.toBeInTheDocument(); expect(current().steps[1].execution.tools.kind).toBe('selected');
    fireEvent.click(within(screen.getByRole('navigation', { name: '计划步骤' })).getByRole('button', { name: /整理材料/ }));
    expect(await screen.findByRole('checkbox', { name: /证据复核/ })).toBeChecked(); expect(current().steps[0].execution.tools).toMatchObject({ resources: [{ resource_id: 'review', version: '5' }] });
  });
  it('edits requirements, independent dependencies, review points, order and deletions without imposing stages', () => {
    render(<Editor/>); fireEvent.change(screen.getByLabelText('步骤标题'), { target: { value: '自主步骤' } }); fireEvent.change(screen.getByLabelText('步骤目标'), { target: { value: '新目标' } }); fireEvent.change(screen.getByLabelText('工作范围'), { target: { value: '新范围' } }); fireEvent.change(screen.getByLabelText(/交付内容/), { target: { value: '一\n二\n' } }); fireEvent.change(screen.getByLabelText(/完成标准/), { target: { value: '标准' } });
    expect(current().steps[0].requirements).toMatchObject({ goal: '新目标', work_scope: '新范围', deliverables: ['一', '二', ''] }); expect(screen.getByRole('button', { name: '删除当前步骤' })).toBeDisabled();
    fireEvent.click(within(screen.getByRole('navigation', { name: '计划步骤' })).getByRole('button', { name: /比较方法/ })); fireEvent.click(screen.getByRole('checkbox', { name: '自主步骤' })); expect(current().steps[1].depends_on).toEqual([]); fireEvent.click(screen.getByRole('checkbox', { name: /此步骤必须由用户验收/ })); expect(current().steps[1].review_policy).toBe('user_required');
    fireEvent.click(screen.getByRole('button', { name: '上移步骤' })); expect(current().steps[0].step_id).toBe('compare'); fireEvent.click(screen.getByRole('button', { name: '下移步骤' })); expect(current().steps[1].step_id).toBe('compare'); fireEvent.click(screen.getByRole('button', { name: '删除当前步骤' })); expect(current().steps).toHaveLength(1); fireEvent.click(screen.getByRole('button', { name: '添加步骤' })); expect(current().steps).toHaveLength(2);
  });
  it('adds and maps logical roles without storing runtime instances', () => {
    render(<Editor/>); fireEvent.click(screen.getByText(/逻辑角色 ·/)); fireEvent.click(screen.getByRole('button', { name: '添加角色' })); const role = current().roles[1]; fireEvent.change(screen.getByLabelText(`${role.label}的角色名称`), { target: { value: '自定义审查' } }); fireEvent.change(screen.getByLabelText('自定义审查的工作说明'), { target: { value: '按证据审查' } }); fireEvent.change(screen.getByLabelText('步骤角色'), { target: { value: role.role_id } }); expect(current().steps[0].role_id).toBe(role.role_id); expect(current().roles[1].instructions).toBe('按证据审查');
  });
  it('configures actual model/turn/tool intentions and clearly removes unsupported external selections', () => {
    const initial = definition(); initial.steps[0].execution.tools = { kind: 'selected', builtin_tools: ['Read'], mcp_servers: ['source-mcp'], skills: ['source-skill'] }; render(<Editor initial={initial}/>); fireEvent.click(screen.getByText('模型、工具与单次运行上限'));
    expect(screen.getByText(/source-mcp、source-skill/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '移除这些不受支持的选择' })); fireEvent.click(screen.getByRole('checkbox', { name: 'Edit' })); fireEvent.change(screen.getByLabelText('模型选择'), { target: { value: 'explicit' } }); fireEvent.change(screen.getByLabelText('指定模型'), { target: { value: 'my-model' } }); fireEvent.change(screen.getByLabelText(/单次运行原生输入轮次上限/), { target: { value: '6' } });
    expect(current().steps[0].execution).toEqual({ model: { kind: 'explicit', id: 'my-model' }, tools: { kind: 'selected', builtin_tools: ['Read', 'Edit'], mcp_servers: [], skills: [] }, per_run_max_turns: 6 }); fireEvent.change(screen.getByLabelText('工具选择'), { target: { value: 'inherit' } }); fireEvent.change(screen.getByLabelText('模型选择'), { target: { value: 'inherit' } }); expect(screen.getByText(/完整工具库存未知/)).toBeVisible();
  });
  it('shows dependency context and prevents a circular selection without blocking its removal', () => {
    render(<Editor/>); expect(screen.getByRole('checkbox', { name: /比较方法/ })).toBeDisabled();
    expect(screen.getByText('该步骤已依赖当前步骤，不能互相等待')).toBeVisible();
    fireEvent.click(within(screen.getByRole('navigation', { name: '计划步骤' })).getByRole('button', { name: /比较方法/ }));
    const dependency = screen.getByRole('checkbox', { name: '整理材料' }); expect(dependency).toBeEnabled(); fireEvent.click(dependency);
    expect(current().steps[1].depends_on).toEqual([]);
  });
  it('focuses an invalid field in another step and opens its collapsed execution settings', () => {
    const value = definition(); value.steps[1].execution.model = { kind: 'explicit', id: '' };
    const { rerender } = render(<DefinitionEditor value={value} onChange={vi.fn()} disabled={false}/>);
    rerender(<DefinitionEditor value={value} onChange={vi.fn()} disabled={false} issue={definitionIssues(value)[0]}/>);
    expect(screen.getByLabelText('指定模型')).toHaveFocus(); expect(screen.getByLabelText('指定模型')).toHaveAttribute('aria-invalid', 'true');
    expect(screen.getByLabelText('指定模型').closest('details')).toHaveAttribute('open');
    expect(screen.getByRole('alert')).toHaveTextContent('比较方法');
    expect(screen.getByLabelText('指定模型').closest('label')?.parentElement).toContainElement(screen.getByRole('alert'));
  });
  it('keeps a requirement error beside its focused field instead of above the whole step', () => {
    const value = definition(); value.steps[1].requirements.acceptance_criteria = [];
    render(<DefinitionEditor value={value} onChange={vi.fn()} disabled={false} issue={definitionIssues(value)[0]}/>);
    const criteria = screen.getByLabelText(/完成标准/); const error = screen.getByRole('alert');
    expect(criteria).toHaveFocus(); expect(criteria).toHaveAccessibleDescription('请补全“比较方法”的完成标准。');
    expect(criteria.closest('label')?.parentElement).toContainElement(error);
    expect(error).toHaveAttribute('id', criteria.getAttribute('aria-describedby'));
  });
  it('marks only the role that needs a name and shows its error beside that role', () => {
    const value = definition(); value.roles[0].label = ''; value.roles.push({ role_id: 'review', label: '审查者', instructions: '' });
    render(<DefinitionEditor value={value} onChange={vi.fn()} disabled={false} issue={definitionIssues(value)[0]}/>);
    const missing = screen.getByLabelText('未命名角色的角色名称'); const named = screen.getByLabelText('审查者的角色名称');
    expect(missing).toHaveFocus(); expect(missing).toHaveAttribute('aria-invalid', 'true'); expect(named).not.toHaveAttribute('aria-invalid');
    expect(missing.closest('label')?.parentElement).toContainElement(screen.getByRole('alert'));
  });
  it('moves a step with Alt+arrows and gives the newly added step a usable focus', () => {
    render(<Editor/>); const nav = within(screen.getByRole('navigation', { name: '计划步骤' }));
    const compare = nav.getByRole('button', { name: /比较方法/ }); compare.focus(); fireEvent.keyDown(compare, { key: 'ArrowUp', altKey: true });
    expect(current().steps[0].step_id).toBe('compare'); expect(compare).toHaveFocus(); expect(current().steps[0].depends_on).toEqual(['collect']);
    expect(nav.getByRole('status')).toHaveTextContent('已移到第 1 项');
    fireEvent.click(screen.getByRole('button', { name: '添加步骤' })); expect(screen.getByLabelText('步骤标题')).toHaveFocus();
  });
});
