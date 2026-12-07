import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { material, materialIndex } from '../test/materialFixtures';
import MaterialRow from './MaterialRow';
import MaterialSelection from './MaterialSelection';
import { materialRef, materialSourceSummary } from './presentation';
import type { MaterialView } from './types';

function imported(version: string): MaterialView {
  return material({ material_id: `local-copy-${version}`, title: '对照实验计划', category: '计划', version: '1', latest_version: '1',
    shared_source: { publication_id: `opaque-publication-${version}`, project_id: 'opaque-project', conversation_id: 'opaque-conversation', conversation_name: '主要对话', material_id: 'opaque-source-material', version, origin: null },
  });
}

describe('imported material source summaries', () => {
  it('formats the human source and exact source version without including identifiers', () => {
    expect(materialSourceSummary(imported('9007199254740993').shared_source)).toBe('来自「主要对话」· 源版本 v9007199254740993');
    expect(materialSourceSummary(undefined)).toBeNull();
    expect(materialSourceSummary(null)).toBeNull();
  });

  it('distinguishes equal-title local v1 library rows without changing their local references', () => {
    const first = imported('1'); const second = imported('2'); const opened = vi.fn();
    const { container } = render(<>{[first, second].map(value => <MaterialRow key={value.material_id} value={value} onClick={() => opened(materialRef(value))}/>)}</>);
    const firstRow = screen.getByRole('button', { name: /对照实验计划.*源版本 v1/ });
    const secondRow = screen.getByRole('button', { name: /对照实验计划.*源版本 v2/ });
    for (const row of [firstRow, secondRow]) {
      expect(within(row).getByText('计划 · 过程记录')).toBeVisible();
      expect(within(row).getByText('v1', { selector: '.material-row-version' })).toBeVisible();
    }
    expect(within(firstRow).getByText('来自「主要对话」· 源版本 v1')).toBeVisible();
    expect(within(secondRow).getByText('来自「主要对话」· 源版本 v2')).toBeVisible();
    expect(container).not.toHaveTextContent('opaque-'); expect(container).not.toHaveTextContent('local-copy-');
    fireEvent.click(secondRow); expect(opened).toHaveBeenLastCalledWith({ material_id: second.material_id, version: '1' });
    fireEvent.click(firstRow); expect(opened).toHaveBeenLastCalledWith({ material_id: first.material_id, version: '1' });
  });

  it('keeps non-imported material and bounded-index library rows unchanged', () => {
    const opened = vi.fn(); const value = material();
    const { container, rerender } = render(<MaterialRow value={value} onClick={opened}/>);
    const original = container.textContent;
    expect(container.querySelector('.material-source-summary')).toBeNull();
    rerender(<MaterialRow value={materialIndex(value)} onClick={opened}/>);
    expect(container.textContent).toBe(original); expect(container.querySelector('.material-source-summary')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /研究问题与验证计划/ })); expect(opened).toHaveBeenCalledOnce();
  });

  it('distinguishes input candidates by source version while selecting the local id and version', () => {
    const first = imported('1'); const second = imported('2'); const plain = material(); const changed = vi.fn();
    const api = new ApiClient('key'); const history = vi.spyOn(api, 'materialVersions');
    const { container, rerender } = render(<MaterialSelection api={api} projectId="p" items={[first, second, plain]} selected={[]} onChange={changed} connected={false} onFailure={vi.fn()}/>);
    const secondBox = screen.getByRole('checkbox', { name: /对照实验计划.*源版本 v2/ });
    expect(screen.getByRole('checkbox', { name: /对照实验计划.*源版本 v1/ })).not.toBeChecked();
    const plainBox = screen.getByRole('checkbox', { name: '研究问题与验证计划 计划 · 过程记录' });
    expect(plainBox.closest('label')?.querySelector('.material-source-summary')).toBeNull();
    expect(container).not.toHaveTextContent('opaque-'); expect(container).not.toHaveTextContent('local-copy-');
    fireEvent.click(secondBox); expect(changed).toHaveBeenLastCalledWith([{ material_id: second.material_id, version: '1' }]);
    rerender(<MaterialSelection api={api} projectId="p" items={[first, second, plain]} selected={[materialRef(second)]} onChange={changed} connected={false} onFailure={vi.fn()}/>);
    expect(screen.getByRole('checkbox', { name: /对照实验计划.*源版本 v2/ })).toBeChecked();
    expect(screen.getByRole('combobox', { name: '对照实验计划的版本' })).toHaveValue('1');
    expect(screen.getByRole('option', { name: /v1 · 最新/ })).toBeVisible();
    expect(history).not.toHaveBeenCalled();
  });

  it('shows the saved source summary when an existing selection loads its exact historical version', async () => {
    const value = imported('2'); const api = new ApiClient('key');
    const history = vi.spyOn(api, 'materialVersions').mockResolvedValue({ items: [value], total: 1, next_after: null });
    render(<MaterialSelection api={api} projectId="p" items={[materialIndex(value)]} selected={[materialRef(value)]} onChange={vi.fn()} connected onFailure={vi.fn()}/>);
    expect(await screen.findByRole('checkbox', { name: /对照实验计划.*源版本 v2/ })).toBeChecked();
    expect(screen.getByRole('combobox', { name: '对照实验计划的版本' })).toHaveValue('1');
    expect(history).toHaveBeenCalledWith('p', value.material_id);
  });
});
