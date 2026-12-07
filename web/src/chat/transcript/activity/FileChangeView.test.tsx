import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../../api';
import { activity, feedDiff, feedInstances, fileChange } from '../../../test/feedFixtures';
import type { ActivitySummary } from '../../feed/types';
import { TranscriptProvider, type TranscriptLoaders } from '../context';
import FileChangeView from './FileChangeView';

function view(item: ActivitySummary, loaders?: TranscriptLoaders) {
  return render(<TranscriptProvider instances={feedInstances} loaders={loaders}><FileChangeView activity={item}/></TranscriptProvider>);
}
const fileRow = (path: string) => screen.getByText(path).closest('li')!;

describe('file change card', () => {
  it('lists files with change type and line counts, and gives a private file no diff link', () => {
    view(fileChange, { detail: vi.fn() });
    const feed = fileRow('crates/prismlab-web/src/feed.rs'); expect(within(feed).getByText('修改')).toBeVisible(); expect(within(feed).getByText('+12 −3')).toBeVisible();
    expect(within(feed).getByRole('button', { name: '查看差异' })).toHaveAttribute('aria-expanded', 'false');
    const secret = fileRow('.env'); expect(within(secret).getByText('内容已隐藏')).toBeVisible(); expect(within(secret).queryByRole('button')).not.toBeInTheDocument();
    expect(screen.getByText('含私有文件：只显示路径，内容与差异已隐藏。')).toBeVisible();
  });
  it('loads a diff only when that file is expanded', async () => {
    const load = vi.fn().mockResolvedValue(feedDiff); view(fileChange, { detail: load });
    expect(load).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '查看差异' })); expect(screen.getByText('正在读取差异…')).toBeVisible();
    expect(await screen.findByRole('region', { name: 'crates/prismlab-web/src/feed.rs 的差异' })).toBeVisible();
    expect(load).toHaveBeenCalledWith(fileChange.id, 'd1'); expect(screen.getByText('return Err(invalid_input("limit"));', { exact: false })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '收起差异' })); expect(screen.queryByRole('region')).not.toBeInTheDocument();
  });
  it('reports a failed diff read and retries on request', async () => {
    const load = vi.fn().mockRejectedValueOnce(new ApiError('not_found', '差异不存在', 404)).mockResolvedValue(feedDiff); view(fileChange, { detail: load });
    fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('差异没有载入，请重试。');
    fireEvent.click(screen.getByRole('button', { name: '重试' })); await waitFor(() => expect(screen.getByRole('region')).toBeVisible()); expect(load).toHaveBeenCalledTimes(2);
  });
  it('keeps the old diff labelled and a retry visible when its updated revision cannot be read', async () => {
    const load = vi.fn().mockResolvedValueOnce(feedDiff).mockRejectedValueOnce(new ApiError('offline', '更新读取失败'));
    const { rerender } = view(fileChange, { detail: load }); fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
    await screen.findByRole('region');
    rerender(<TranscriptProvider instances={feedInstances} loaders={{ detail: load }}><FileChangeView activity={{ ...fileChange, rev: '2000' }}/></TranscriptProvider>);
    expect(await screen.findByRole('alert')).toHaveTextContent('更新读取失败'); expect(screen.getByRole('region')).toBeVisible();
    expect(screen.getByText('以下为上次读取的差异，新版本尚未读到。')).toBeVisible();
    load.mockResolvedValue({ ...feedDiff, text: '@@ -1 +1 @@\n-old\n+new revision' }); fireEvent.click(screen.getByRole('button', { name: '重试' }));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument()); expect(screen.getByText('new revision')).toBeVisible();
  });
  it('rejects an unbound diff instead of showing another file under the selected path', async () => {
    const load = vi.fn().mockResolvedValue({ ...feedDiff, file_path: 'another-file.ts' }); view(fileChange, { detail: load });
    fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('不属于所选文件'); expect(screen.queryByRole('region')).not.toBeInTheDocument();
  });
  it('does not infer a diff when none was provided or no loader exists', () => {
    const { unmount } = view(activity({ kind: 'file_change', files: [{ path: 'notes.md', hidden: false, change: 'added', additions: 4, deletions: null, detail_id: null }] }), { detail: vi.fn() });
    expect(screen.getByText('未提供差异')).toBeVisible(); expect(screen.getByText('新增')).toBeVisible(); expect(screen.getByText('+4')).toBeVisible(); unmount();
    view(fileChange); expect(screen.getAllByText('未提供差异')).toHaveLength(1);
  });
  it('keeps hidden paths and empty lists honest', () => {
    const { rerender } = view(activity({ kind: 'file_change', files: [{ path: null, hidden: true, change: 'unknown', additions: null, deletions: null, detail_id: null }] }));
    expect(screen.getByText('路径已隐藏')).toBeVisible(); expect(screen.getByText('变更')).toBeVisible();
    rerender(<TranscriptProvider instances={feedInstances}><FileChangeView activity={activity({ kind: 'file_change', files: [] })}/></TranscriptProvider>);
    expect(screen.getByText('未提供文件清单。')).toBeVisible();
  });
});
