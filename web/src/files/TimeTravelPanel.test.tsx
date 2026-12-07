import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import TimeTravelPanel, {
  ACTIVITY_ACK_LABEL,
  BACKUP_NOTICE,
  DELETE_EXTRA_LABEL,
  SKIPPED_PREVIEW_LIMIT,
  formatSnapshotTime,
  fromRustRestorePreview,
  fromRustRestoreReceipt,
  fromRustTimeTravelEntry,
  toRustRestoreRequestPayload,
  type RestorePreview,
  type RestoreReceipt,
  type TimeTravelEntry,
} from './TimeTravelPanel';

const baseTime = Date.UTC(2026, 10, 26, 6, 15, 0);

const sourcePath = (name: string) =>
  existsSync(resolve(process.cwd(), 'src/files', name))
    ? resolve(process.cwd(), 'src/files', name)
    : resolve(process.cwd(), 'web/src/files', name);

function entry(overrides: Partial<TimeTravelEntry> = {}): TimeTravelEntry {
  return {
    id: 'snap-2',
    revision: 2,
    conversationId: 'conv-a',
    turnId: 'turn-2',
    label: '第二轮 · 数据清洗',
    createdAtMs: baseTime,
    fileCount: 12,
    totalBytes: 4096,
    skippedCount: 0,
    skippedPaths: [],
    isPreRestoreBackup: false,
    ...overrides,
  };
}

function preview(overrides: Partial<RestorePreview> = {}): RestorePreview {
  return {
    targetSnapshotId: 'snap-2',
    targetRevision: 2,
    currentRevision: 7,
    toRestore: ['notes/plan.md'],
    toCreate: ['experiments/run-03.log'],
    toDelete: ['scratch/tmp.txt'],
    unchangedCount: 9,
    skippedPaths: [],
    concurrentActivityWarning: null,
    ...overrides,
  };
}

function receipt(overrides: Partial<RestoreReceipt> = {}): RestoreReceipt {
  return {
    backupSnapshotId: 'snap-8',
    restoredFiles: ['notes/plan.md'],
    createdFiles: ['experiments/run-03.log'],
    deletedFiles: [],
    newRevision: 8,
    ...overrides,
  };
}

describe('TimeTravelPanel', () => {
  it('explains the empty timeline accurately for non-Git auto and manual snapshots', () => {
    render(<TimeTravelPanel entries={[]} onPreviewRestore={vi.fn()} onApplyRestore={vi.fn()} />);

    expect(screen.getByText('快照')).toBeInTheDocument();
    expect(screen.getByText('还没有快照')).toBeInTheDocument();
    expect(
      screen.getByText(/非 Git 工作区会在文件有变化的轮次开始前自动快照/),
    ).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '预览差异' })).not.toBeInTheDocument();
    expect(
      screen.getByText(
        '自动快照保留最近 40 份；快照不含 .env、密钥文件、.git 和 node_modules。',
      ),
    ).toBeInTheDocument();
  });

  it('renders revisions, honest skip counts and distinct auto/manual/pre-restore trigger badges', () => {
    const entries = [
      entry({
        id: 'snap-1',
        revision: 1,
        turnId: 'turn-1',
        label: '轮次前自动快照',
        createdAtMs: baseTime - 60_000,
        trigger: 'auto_pre_turn',
      }),
      entry({
        id: 'snap-2',
        revision: 2,
        turnId: '',
        label: '第二轮 · 数据清洗',
        trigger: 'manual',
      }),
      entry({
        id: 'snap-3',
        revision: 3,
        turnId: 'restore-snap-2',
        label: 'Before restore: 第二轮 · 数据清洗',
        createdAtMs: baseTime + 60_000,
        skippedCount: 2,
        skippedPaths: ['.env', 'node_modules'],
        isPreRestoreBackup: true,
        trigger: 'pre_restore_backup',
      }),
    ];
    render(<TimeTravelPanel entries={entries} onPreviewRestore={vi.fn()} onApplyRestore={vi.fn()} />);

    expect(screen.getByText('r1')).toBeInTheDocument();
    expect(screen.getByText('r2')).toBeInTheDocument();
    expect(screen.getByText('r3')).toBeInTheDocument();
    expect(screen.getByText('轮次前自动快照')).toBeInTheDocument();
    expect(screen.getByText('第二轮 · 数据清洗')).toBeInTheDocument();
    expect(screen.getByText('Before restore: 第二轮 · 数据清洗')).toBeInTheDocument();
    expect(screen.getByText(formatSnapshotTime(baseTime))).toBeInTheDocument();
    expect(screen.getAllByText('12 个文件')).toHaveLength(3);
    expect(screen.getByText('跳过 2 个')).toBeInTheDocument();
    expect(screen.getByText('自动快照')).toBeInTheDocument();
    expect(screen.getByText('手动快照')).toBeInTheDocument();
    expect(screen.getByText('恢复前备份')).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: '预览差异' })).toHaveLength(3);
  });

  it('loads the diff for the clicked snapshot and labels every change group', async () => {
    const user = userEvent.setup();
    const onPreviewRestore = vi.fn().mockResolvedValue(preview());
    render(<TimeTravelPanel entries={[entry()]} onPreviewRestore={onPreviewRestore} onApplyRestore={vi.fn()} />);

    await user.click(screen.getByRole('button', { name: '预览差异' }));

    expect(onPreviewRestore).toHaveBeenCalledWith('snap-2');
    expect(await screen.findByText('恢复到 r2')).toBeInTheDocument();
    expect(screen.getByText('当前版本 r7')).toBeInTheDocument();
    expect(screen.getByText('notes/plan.md')).toBeInTheDocument();
    expect(screen.getByText('experiments/run-03.log')).toBeInTheDocument();
    expect(screen.getByText('scratch/tmp.txt')).toBeInTheDocument();
    expect(screen.getByText('新增（保留）')).toBeInTheDocument();
    expect(screen.getByText('+1')).toBeInTheDocument();
    expect(screen.getByText('~1')).toBeInTheDocument();
    expect(screen.getByText('-1')).toBeInTheDocument();
    expect(screen.getByText('9')).toBeInTheDocument();
    expect(screen.getByText(BACKUP_NOTICE)).toBeInTheDocument();
  });

  it('requires explicit acknowledgement for shared-workspace activity and sends a revision-locked request', async () => {
    const user = userEvent.setup();
    const onApplyRestore = vi.fn().mockResolvedValue(receipt());
    render(
      <TimeTravelPanel
        entries={[entry()]}
        activeOtherConversations={['conv-b', 'conv-c']}
        onPreviewRestore={vi.fn().mockResolvedValue(
          preview({ concurrentActivityWarning: '对话 conv-b 正在写入 experiments/' }),
        )}
        onApplyRestore={onApplyRestore}
      />,
    );

    await user.click(screen.getByRole('button', { name: '预览差异' }));

    const confirm = await screen.findByRole('button', { name: '确认恢复' });
    const acknowledgement = screen.getByRole('checkbox', { name: ACTIVITY_ACK_LABEL });
    const deleteExtra = screen.getByRole('checkbox', { name: DELETE_EXTRA_LABEL });

    expect(confirm).toBeDisabled();
    expect(acknowledgement).not.toBeChecked();
    expect(deleteExtra).not.toBeChecked();
    expect(screen.getByText('对话 conv-b 正在写入 experiments/')).toBeInTheDocument();
    expect(screen.getByText('活动对话：conv-b、conv-c')).toBeInTheDocument();

    await user.click(acknowledgement);
    expect(confirm).toBeEnabled();

    await user.click(confirm);

    expect(onApplyRestore).toHaveBeenCalledWith({
      targetSnapshotId: 'snap-2',
      expectedRevision: 7,
      activeOtherConversations: ['conv-b', 'conv-c'],
      allowWithActiveConversations: true,
      deleteExtraFiles: false,
    });
    expect(await screen.findByText(/已恢复到 r2/)).toBeInTheDocument();
    expect(screen.getByText('snap-8')).toBeInTheDocument();
    expect(screen.getByText(/新版本 r8/)).toBeInTheDocument();
  });

  it('maps time-travel DTOs cleanly to and from Rust snake_case wire payloads', () => {
    const mappedEntry = fromRustTimeTravelEntry({
      id: 'snapshot_1',
      revision: 4,
      conversation_id: 'conv-1',
      turn_id: 'turn-4',
      label: '清洗实验脚本',
      created_at_ms: baseTime,
      file_count: 8,
      total_bytes: 2048,
      skipped_count: 1,
      skipped_paths: ['.env'],
      is_pre_restore_backup: true,
    });
    expect(mappedEntry).toEqual({
      id: 'snapshot_1',
      revision: 4,
      conversationId: 'conv-1',
      turnId: 'turn-4',
      label: '清洗实验脚本',
      createdAtMs: baseTime,
      fileCount: 8,
      totalBytes: 2048,
      skippedCount: 1,
      skippedPaths: ['.env'],
      isPreRestoreBackup: true,
      trigger: 'pre_restore_backup',
    });

    const mappedAutoEntry = fromRustTimeTravelEntry({
      id: 'snapshot_auto',
      revision: 5,
      conversation_id: 'conv-1',
      turn_id: 'turn-5',
      label: '轮次前自动快照',
      created_at_ms: baseTime + 1000,
      file_count: 8,
      total_bytes: 2048,
      skipped_count: 0,
      skipped_paths: [],
      is_pre_restore_backup: false,
      trigger: 'auto_pre_turn',
    });
    expect(mappedAutoEntry.trigger).toBe('auto_pre_turn');

    const mappedLegacyManual = fromRustTimeTravelEntry({
      id: 'snapshot_legacy',
      revision: 1,
      conversation_id: 'conv-1',
      turn_id: '',
      label: '手动基线',
      created_at_ms: baseTime,
      file_count: 3,
      total_bytes: 512,
      skipped_count: 0,
      skipped_paths: [],
      is_pre_restore_backup: false,
    });
    expect(mappedLegacyManual.trigger).toBe('manual');

    const mappedPreview = fromRustRestorePreview({
      target_snapshot_id: 'snapshot_1',
      target_revision: 4,
      current_revision: 7,
      to_restore: ['notes/plan.md'],
      to_create: ['experiments/run.py'],
      to_delete: ['scratch/tmp.txt'],
      unchanged_count: 5,
      skipped_paths: ['.env', 'data/huge.bin'],
      concurrent_activity_warning: 'active conv-b',
    });
    expect(mappedPreview).toEqual({
      targetSnapshotId: 'snapshot_1',
      targetRevision: 4,
      currentRevision: 7,
      toRestore: ['notes/plan.md'],
      toCreate: ['experiments/run.py'],
      toDelete: ['scratch/tmp.txt'],
      unchangedCount: 5,
      skippedPaths: ['.env', 'data/huge.bin'],
      concurrentActivityWarning: 'active conv-b',
    });

    const wireRequest = toRustRestoreRequestPayload({
      targetSnapshotId: 'snapshot_1',
      expectedRevision: 7,
      activeOtherConversations: ['conv-b', 'conv-c'],
      allowWithActiveConversations: true,
      deleteExtraFiles: true,
    });
    expect(wireRequest).toEqual({
      target_snapshot_id: 'snapshot_1',
      expected_revision: 7,
      active_other_conversations: ['conv-b', 'conv-c'],
      allow_with_active_conversations: true,
      delete_extra_files: true,
    });

    const mappedReceipt = fromRustRestoreReceipt({
      backup_snapshot_id: 'snapshot_8',
      restored_files: ['notes/plan.md'],
      created_files: ['experiments/run.py'],
      deleted_files: ['scratch/tmp.txt'],
      new_revision: 8,
    });
    expect(mappedReceipt).toEqual({
      backupSnapshotId: 'snapshot_8',
      restoredFiles: ['notes/plan.md'],
      createdFiles: ['experiments/run.py'],
      deletedFiles: ['scratch/tmp.txt'],
      newRevision: 8,
    });
  });

  it('lists concrete skipped paths with a bounded toggle and explains whole-restore rejection on overlap', async () => {
    const user = userEvent.setup();
    const skippedPaths = [
      '.env',
      'secrets/token.key',
      'links/external-data',
      'blobs/raw-1.bin',
      'blobs/raw-2.bin',
      'blobs/raw-3.bin',
      'blobs/raw-4.bin',
    ];
    expect(skippedPaths.length).toBeGreaterThan(SKIPPED_PREVIEW_LIMIT);

    render(
      <TimeTravelPanel
        entries={[entry()]}
        onPreviewRestore={vi.fn().mockResolvedValue(preview({ skippedPaths }))}
        onApplyRestore={vi.fn()}
      />,
    );

    await user.click(screen.getByRole('button', { name: '预览差异' }));

    expect(await screen.findByText('7 个路径无法比较，已跳过。')).toBeInTheDocument();
    expect(screen.getByText('与下列路径重叠时，整次恢复会被拒绝。')).toBeInTheDocument();
    expect(screen.getByText('.env')).toBeInTheDocument();
    expect(screen.getByText('blobs/raw-2.bin')).toBeInTheDocument();
    expect(screen.queryByText('blobs/raw-3.bin')).not.toBeInTheDocument();

    const expandButton = screen.getByRole('button', { name: '展开其余 2 个' });
    expect(expandButton).toHaveAttribute('aria-expanded', 'false');
    await user.click(expandButton);

    expect(screen.getByText('blobs/raw-3.bin')).toBeInTheDocument();
    expect(screen.getByText('blobs/raw-4.bin')).toBeInTheDocument();
    const collapseButton = screen.getByRole('button', { name: '收起' });
    expect(collapseButton).toHaveAttribute('aria-expanded', 'true');
    await user.click(collapseButton);
    expect(screen.queryByText('blobs/raw-4.bin')).not.toBeInTheDocument();
  });

  it('recovers from a stale revision with one-click re-preview', async () => {
    const user = userEvent.setup();
    const onPreviewRestore = vi
      .fn()
      .mockResolvedValueOnce(preview())
      .mockResolvedValueOnce(preview({ currentRevision: 9 }));
    const onApplyRestore = vi.fn().mockRejectedValue({
      code: 'revisionConflict',
      message: 'workspace timeline revision changed (expected 7, found 9)',
    });
    render(<TimeTravelPanel entries={[entry()]} onPreviewRestore={onPreviewRestore} onApplyRestore={onApplyRestore} />);

    await user.click(screen.getByRole('button', { name: '预览差异' }));
    await user.click(await screen.findByRole('button', { name: '确认恢复' }));

    expect(await screen.findByText('工作区已变化，请重新预览。')).toBeInTheDocument();
    const retry = screen.getByRole('button', { name: '重新预览' });
    expect(onPreviewRestore).toHaveBeenCalledTimes(1);

    await user.click(retry);

    expect(onPreviewRestore).toHaveBeenCalledTimes(2);
    expect(await screen.findByText('当前版本 r9')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '确认恢复' })).toBeEnabled();
  });

  it('keeps the panel free of inline styles, self-imported css, and ensures coarse touch targets', async () => {
    const user = userEvent.setup();
    const { container } = render(
      <TimeTravelPanel
        entries={[entry()]}
        onPreviewRestore={vi.fn().mockResolvedValue(preview())}
        onApplyRestore={vi.fn()}
      />,
    );
    await user.click(screen.getByRole('button', { name: '预览差异' }));

    expect(container.innerHTML).not.toContain('style=');
    expect(container.innerHTML).not.toContain('<style');

    const tsx = readFileSync(sourcePath('TimeTravelPanel.tsx'), 'utf8');
    const css = readFileSync(sourcePath('time-travel-panel.css'), 'utf8');
    expect(tsx).not.toContain('style={');
    expect(tsx).not.toContain('<style');
    expect(tsx).not.toContain('time-travel-panel.css');
    expect(css).not.toContain('style=');
    expect(css).not.toContain('<style');
    expect(css).toMatch(/@media\s*\(pointer:\s*coarse\)[\s\S]*\.tt-icon-button[\s\S]*min-height:\s*(?:var\(--touch-target,\s*44px\)|44px)/);
    expect(css).toMatch(/@media\s*\(pointer:\s*coarse\)[\s\S]*\.tt-action[\s\S]*min-height:\s*(?:var\(--touch-target,\s*44px\)|44px)/);
  });
});
