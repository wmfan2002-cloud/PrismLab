import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import type { ResourceView } from './types';
import PinnedResourceSelection from './PinnedResourceSelection';
import SkillImportDialog, { readSkillFiles } from './SkillImportDialog';

const skill: ResourceView = { resource_id: 'review', version: '2', updated_at_ms: 1, definition: { kind: 'skill', name: '证据复核', description: '核对来源', native_format_verified: false, files: [{ path: 'SKILL.md', byte_length: 40 }] } };
function textFile(name: string, text: string, relativePath = '') {
  const bytes = new TextEncoder().encode(text); const file = new File([bytes], name, { type: 'text/plain' });
  Object.defineProperty(file, 'arrayBuffer', { configurable: true, value: async () => bytes.buffer });
  Object.defineProperty(file, 'webkitRelativePath', { value: relativePath }); return file;
}

describe('pinned resource selection and Skill import', () => {
  it('reads only library metadata and requires an explicit choice to replace a selected version', async () => {
    const api = new ApiClient('token'); const read = vi.spyOn(api, 'resources').mockResolvedValue({ items: [skill] }); const change = vi.fn();
    render(<PinnedResourceSelection api={api} value={[{ resource_id: 'review', version: '1', kind: 'skill' }]} onChange={change}/>);
    expect(await screen.findByText(/已选 v1，资源库现在是 v2/)).toBeVisible(); expect(change).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '改选证据复核当前版本 v2' }));
    expect(change).toHaveBeenCalledWith([{ resource_id: 'review', version: '2', kind: 'skill' }]); expect(read).toHaveBeenCalledOnce();
  });

  it('preserves missing selections when the resource read fails and allows retry without native probing', async () => {
    const api = new ApiClient('token'); const read = vi.spyOn(api, 'resources').mockRejectedValueOnce(new ApiError('network_error', '暂时无法读取')).mockResolvedValue({ items: [skill] }); const change = vi.fn();
    render(<PinnedResourceSelection api={api} value={[{ resource_id: 'review', version: '2', kind: 'skill' }]} onChange={change}/>);
    await screen.findByRole('alert'); expect(change).not.toHaveBeenCalled(); expect(screen.getByText(/保留选择 review v2/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新读取资源' })); await screen.findByRole('checkbox', { name: /证据复核/ });
    expect(change).not.toHaveBeenCalled(); expect(read).toHaveBeenCalledTimes(2);
  });

  it('imports exact UTF-8 package paths and rejects missing entry, duplicate paths, scripts and invalid encoding', async () => {
    const root = textFile('SKILL.md', '---\nname: review\n---\n正文', 'review/SKILL.md');
    const ref = textFile('method.md', '  retain whitespace\n', 'review/references/method.md');
    expect(await readSkillFiles([root, ref])).toEqual({ files: [{ path: 'SKILL.md', text: '---\nname: review\n---\n正文' }, { path: 'references/method.md', text: '  retain whitespace\n' }] });
    await expect(readSkillFiles([ref])).rejects.toThrow('根目录必须包含 SKILL.md');
    await expect(readSkillFiles([root, root])).rejects.toThrow('重复路径');
    await expect(readSkillFiles([root, textFile('run.sh', 'script')])).rejects.toThrow('仅支持有界文本文件');
    const invalid = textFile('SKILL.md', 'x'); Object.defineProperty(invalid, 'arrayBuffer', { value: async () => new Uint8Array([255]).buffer });
    await expect(readSkillFiles([invalid])).rejects.toThrow();
  });

  it('keeps an uploaded package through a version conflict and updates only after current-version review', async () => {
    const api = new ApiClient('token'); const saved = vi.fn();
    vi.spyOn(api, 'resources').mockResolvedValue({ items: [skill] });
    vi.spyOn(api, 'resourceExtensions').mockReturnValue({ reviewSkill: vi.fn().mockResolvedValue({ findings: [], held_on_import: false }) } as unknown as ReturnType<ApiClient['resourceExtensions']>);
    const put = vi.spyOn(api, 'putResource').mockRejectedValueOnce(new ApiError('version_conflict', '资源已改变', 409)).mockImplementation(async (id, body) => ({ command_id: body.command_id, resource: { resource_id: id, version: '3', name: body.definition.name, kind: 'skill' }, deleted_id: null }));
    render(<SkillImportDialog api={api} connected initial={{ ...skill, version: '1' }} onClose={vi.fn()} onSaved={saved}/>);
    expect(screen.getByLabelText('技能名称')).toHaveFocus();
    expect(screen.getByLabelText('选择技能目录')).toHaveAccessibleDescription(/包含 SKILL.md.*最多 64 个文件/);
    fireEvent.change(screen.getByLabelText('或选择根目录文本文件'), { target: { files: [textFile('SKILL.md', 'new package')] } });
    await screen.findByRole('region', { name: '技能完整内容与静态证据' });
    await waitFor(() => expect(screen.getByRole('button', { name: '保存 Skill 包' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '保存 Skill 包' })); await screen.findByRole('alert');
    expect(put.mock.calls[0][1]).toMatchObject({ expected_version: '1', definition: { kind: 'skill', bundle: { files: [{ path: 'SKILL.md', text: 'new package' }] } } });
    expect(screen.getByRole('button', { name: '保存 Skill 包' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '载入最新版本' })); await screen.findByText('最新保存版本 v2');
    expect(screen.getByLabelText('技能名称')).toBeDisabled(); expect(screen.getByLabelText('选择技能目录')).toBeDisabled(); expect(screen.getByLabelText('或选择根目录文本文件')).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '保留当前选择' }));
    expect(screen.getByLabelText('选择技能目录')).toBeEnabled();
    fireEvent.click(screen.getByRole('button', { name: '保存 Skill 包' })); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(put.mock.calls[1][1]).toMatchObject({ expected_version: '2', definition: { bundle: { files: [{ path: 'SKILL.md', text: 'new package' }] } } });
  });
});
