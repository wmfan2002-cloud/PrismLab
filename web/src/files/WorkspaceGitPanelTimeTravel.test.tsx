import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import {
  WorkspaceGitPanel,
  type WorkspaceGitApi,
  type WorkspaceGitStatus,
} from './WorkspaceGitPanel';
import {
  ACTIVITY_ACK_LABEL,
  type RestorePreview,
  type RestoreReceipt,
  type TimeTravelEntry,
} from './TimeTravelPanel';

const baseTime = Date.UTC(2026, 10, 26, 8, 30, 0);

const sourcePath = (name: string) =>
  existsSync(resolve(process.cwd(), 'src/files', name))
    ? resolve(process.cwd(), 'src/files', name)
    : resolve(process.cwd(), 'web/src/files', name);

function makeEntry(overrides: Partial<TimeTravelEntry> = {}): TimeTravelEntry {
  return {
    id: 'snap-1',
    revision: 1,
    conversationId: 'conv-1',
    turnId: 'turn-1',
    label: '第一轮 · 基线脚本',
    createdAtMs: baseTime,
    fileCount: 6,
    totalBytes: 2048,
    skippedCount: 0,
    skippedPaths: [],
    isPreRestoreBackup: false,
    ...overrides,
  };
}

function makePreview(overrides: Partial<RestorePreview> = {}): RestorePreview {
  return {
    targetSnapshotId: 'snap-1',
    targetRevision: 1,
    currentRevision: 2,
    toRestore: ['experiments/train.py'],
    toCreate: ['notes/hypothesis.md'],
    toDelete: ['scratch/temp.log'],
    unchangedCount: 4,
    skippedPaths: [],
    concurrentActivityWarning: null,
    ...overrides,
  };
}

function makeReceipt(overrides: Partial<RestoreReceipt> = {}): RestoreReceipt {
  return {
    backupSnapshotId: 'snap-backup-3',
    restoredFiles: ['experiments/train.py'],
    createdFiles: ['notes/hypothesis.md'],
    deletedFiles: [],
    newRevision: 3,
    ...overrides,
  };
}

function makeApi(overrides: Partial<WorkspaceGitApi> = {}): WorkspaceGitApi {
  return {
    gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue({ is_git_repo: false }),
    gitDiff: vi.fn<WorkspaceGitApi['gitDiff']>().mockResolvedValue({ diff: '' }),
    gitLog: vi.fn<WorkspaceGitApi['gitLog']>().mockResolvedValue({ commits: [] }),
    listTimeTravel: vi
      .fn<WorkspaceGitApi['listTimeTravel']>()
      .mockResolvedValue({ currentRevision: 1, entries: [makeEntry()] }),
    captureTimeTravelSnapshot: vi.fn<WorkspaceGitApi['captureTimeTravelSnapshot']>().mockResolvedValue({
      currentRevision: 2,
      entry: makeEntry({
        id: 'snap-2',
        revision: 2,
        label: '手动检查点',
        createdAtMs: baseTime + 60_000,
      }),
    }),
    previewTimeTravelRestore: vi
      .fn<WorkspaceGitApi['previewTimeTravelRestore']>()
      .mockResolvedValue(makePreview()),
    applyTimeTravelRestore: vi
      .fn<WorkspaceGitApi['applyTimeTravelRestore']>()
      .mockResolvedValue(makeReceipt()),
    ...overrides,
  };
}

describe('WorkspaceGitPanel Time Travel integration', () => {
  it('auto-opens the Snapshots tab in a non-Git workspace, loads entries via api.listTimeTravel, and renders trigger badges', async () => {
    const entries = [
      makeEntry({
        id: 'snap-1',
        revision: 1,
        label: '轮次前自动快照',
        trigger: 'auto_pre_turn',
      }),
      makeEntry({
        id: 'snap-2',
        revision: 2,
        label: '清洗完成',
        createdAtMs: baseTime + 120_000,
        fileCount: 9,
        trigger: 'manual',
      }),
    ];
    const api = makeApi({
      gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue({ is_git_repo: false }),
      listTimeTravel: vi
        .fn<WorkspaceGitApi['listTimeTravel']>()
        .mockResolvedValue({ currentRevision: 2, entries }),
    });

    render(
      <WorkspaceGitPanel
        projectId="proj-nongit"
        conversationId="conv-alpha"
        api={api}
        connected={true}
      />,
    );

    expect(await screen.findByText('清洗完成')).toBeInTheDocument();
    expect(screen.getByText('轮次前自动快照')).toBeInTheDocument();
    expect(screen.getByText('自动快照')).toBeInTheDocument();
    expect(screen.getByText('手动快照')).toBeInTheDocument();
    expect(screen.getByText('r2')).toBeInTheDocument();
    expect(screen.getByText('r1')).toBeInTheDocument();
    expect(api.listTimeTravel).toHaveBeenCalledWith('proj-nongit', expect.any(AbortSignal));

    const snapshotsTab = screen.getByRole('tab', { name: /快照/ });
    const gitStatusTab = screen.getByRole('tab', { name: /Git 状态/ });
    expect(snapshotsTab).toHaveAttribute('aria-selected', 'true');
    expect(gitStatusTab).toHaveAttribute('aria-selected', 'false');
    expect(screen.queryByRole('tab', { name: /提交历史/ })).not.toBeInTheDocument();
  });

  it('captures a manual snapshot via api.captureTimeTravelSnapshot, clears the input, and refreshes the timeline', async () => {
    const user = userEvent.setup();
    const initial = [makeEntry({ id: 'snap-1', revision: 1, label: '初始快照' })];
    const created = makeEntry({
      id: 'snap-2',
      revision: 2,
      label: '实验 A 基线',
      createdAtMs: baseTime + 60_000,
    });
    const listTimeTravel = vi
      .fn<WorkspaceGitApi['listTimeTravel']>()
      .mockResolvedValueOnce({ currentRevision: 1, entries: initial })
      .mockResolvedValueOnce({ currentRevision: 2, entries: [created, ...initial] });
    const captureTimeTravelSnapshot = vi
      .fn<WorkspaceGitApi['captureTimeTravelSnapshot']>()
      .mockResolvedValue({ currentRevision: 2, entry: created });
    const api = makeApi({ listTimeTravel, captureTimeTravelSnapshot });

    render(
      <WorkspaceGitPanel
        projectId="proj-cap"
        conversationId="conv-cap"
        api={api}
        connected={true}
      />,
    );

    expect(await screen.findByText('初始快照')).toBeInTheDocument();

    const input = screen.getByPlaceholderText('快照备注（可选）');
    await user.type(input, '  实验 A 基线  ');
    await user.click(screen.getByRole('button', { name: '创建快照' }));

    expect(captureTimeTravelSnapshot).toHaveBeenCalledWith('proj-cap', {
      label: '实验 A 基线',
      conversationId: 'conv-cap',
    });
    expect(await screen.findByText('实验 A 基线')).toBeInTheDocument();
    expect(listTimeTravel).toHaveBeenCalledTimes(2);
    expect(input).toHaveValue('');
  });

  it('runs preview and guarded restore via api.previewTimeTravelRestore and api.applyTimeTravelRestore, then refreshes the timeline', async () => {
    const user = userEvent.setup();
    const snap1 = makeEntry({ id: 'snap-1', revision: 1, label: '回退目标版本' });
    const backup = makeEntry({
      id: 'snap-backup-3',
      revision: 3,
      label: 'Before restore: 回退目标版本',
      isPreRestoreBackup: true,
      createdAtMs: baseTime + 180_000,
    });
    const listTimeTravel = vi
      .fn<WorkspaceGitApi['listTimeTravel']>()
      .mockResolvedValueOnce({ currentRevision: 2, entries: [snap1] })
      .mockResolvedValueOnce({ currentRevision: 3, entries: [backup, snap1] });
    const previewTimeTravelRestore = vi.fn<WorkspaceGitApi['previewTimeTravelRestore']>().mockResolvedValue(
      makePreview({
        targetSnapshotId: 'snap-1',
        targetRevision: 1,
        currentRevision: 2,
        concurrentActivityWarning: '对话 conv-other 正在编辑工作区',
      }),
    );
    const applyTimeTravelRestore = vi
      .fn<WorkspaceGitApi['applyTimeTravelRestore']>()
      .mockResolvedValue(makeReceipt({ backupSnapshotId: 'snap-backup-3', newRevision: 3 }));
    const api = makeApi({
      listTimeTravel,
      previewTimeTravelRestore,
      applyTimeTravelRestore,
    });

    render(
      <WorkspaceGitPanel
        projectId="proj-restore"
        conversationId="conv-restore"
        api={api}
        connected={true}
      />,
    );

    expect(await screen.findByText('回退目标版本')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '预览差异' }));
    expect(previewTimeTravelRestore).toHaveBeenCalledWith('proj-restore', 'snap-1', 'conv-restore');

    const confirmButton = await screen.findByRole('button', { name: '确认恢复' });
    expect(confirmButton).toBeDisabled();

    await user.click(screen.getByRole('checkbox', { name: ACTIVITY_ACK_LABEL }));
    expect(confirmButton).toBeEnabled();

    await user.click(confirmButton);

    expect(applyTimeTravelRestore).toHaveBeenCalledWith(
      'proj-restore',
      {
        targetSnapshotId: 'snap-1',
        expectedRevision: 2,
        activeOtherConversations: [],
        allowWithActiveConversations: true,
        deleteExtraFiles: false,
      },
      'conv-restore',
    );

    expect(await screen.findByText('Before restore: 回退目标版本')).toBeInTheDocument();
    expect(listTimeTravel).toHaveBeenCalledTimes(2);
    expect(screen.getByText(/已恢复到 r1/)).toBeInTheDocument();
  });

  it('shows 3 tabs in a Git repository and lazy-loads snapshots only when switching to Snapshots', async () => {
    const user = userEvent.setup();
    const gitRepoStatus: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      dirty_count: 0,
      files: [],
    };
    const listTimeTravel = vi
      .fn<WorkspaceGitApi['listTimeTravel']>()
      .mockResolvedValue({ currentRevision: 1, entries: [makeEntry({ label: 'Git 仓库内快照' })] });
    const api = makeApi({
      gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue(gitRepoStatus),
      listTimeTravel,
    });

    render(
      <WorkspaceGitPanel
        projectId="proj-git"
        conversationId="conv-git"
        api={api}
        connected={true}
      />,
    );

    expect(await screen.findByText('没有未提交的变更')).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /变更/ })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tab', { name: /提交历史/ })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /快照/ })).toBeInTheDocument();
    expect(listTimeTravel).not.toHaveBeenCalled();

    await user.click(screen.getByRole('tab', { name: /快照/ }));

    expect(await screen.findByText('Git 仓库内快照')).toBeInTheDocument();
    expect(listTimeTravel).toHaveBeenCalledTimes(1);
  });

  it('surfaces load errors with a working Retry button without freezing', async () => {
    const user = userEvent.setup();
    const listTimeTravel = vi
      .fn<WorkspaceGitApi['listTimeTravel']>()
      .mockRejectedValueOnce(new ApiError('timeline_failed', '快照索引读取失败', 500))
      .mockResolvedValueOnce({ currentRevision: 1, entries: [makeEntry({ label: '重试后已恢复' })] });
    const api = makeApi({ listTimeTravel });

    render(
      <WorkspaceGitPanel
        projectId="proj-err"
        conversationId="conv-err"
        api={api}
        connected={true}
      />,
    );

    expect(await screen.findByText('快照没有载入，请重试。')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '重试' }));

    expect(await screen.findByText('重试后已恢复')).toBeInTheDocument();
    await waitFor(() => expect(listTimeTravel).toHaveBeenCalledTimes(2));
  });

  it('contains zero inline style attributes in rendered DOM and panel source files', async () => {
    const user = userEvent.setup();
    const api = makeApi();
    const { container } = render(
      <WorkspaceGitPanel
        projectId="proj-csp"
        conversationId="conv-csp"
        api={api}
        connected={true}
      />,
    );

    expect(await screen.findByText('第一轮 · 基线脚本')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '预览差异' }));
    expect(await screen.findByText('恢复到 r1')).toBeInTheDocument();

    expect(container.innerHTML).not.toContain('style=');
    expect(container.innerHTML).not.toContain('<style');

    const gitTsx = readFileSync(sourcePath('WorkspaceGitPanel.tsx'), 'utf8');
    const gitCss = readFileSync(sourcePath('workspace-git.css'), 'utf8');
    const ttTsx = readFileSync(sourcePath('TimeTravelPanel.tsx'), 'utf8');
    const ttCss = readFileSync(sourcePath('time-travel-panel.css'), 'utf8');

    for (const source of [gitTsx, ttTsx]) {
      expect(source).not.toContain('style={');
      expect(source).not.toContain('<style');
    }
    for (const stylesheet of [gitCss, ttCss]) {
      expect(stylesheet).not.toContain('style=');
      expect(stylesheet).not.toContain('<style');
    }
  });

  it('routes all 4 Time Travel API calls to project-level /time-travel even when using a conversation-scoped ApiClient', async () => {
    const urls: string[] = [];
    const bodies: unknown[] = [];
    const transport: typeof fetch = vi.fn(async (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      urls.push(url);
      bodies.push(init?.body ? JSON.parse(String(init.body)) : null);
      if (url.endsWith('/time-travel')) {
        return new Response(
          JSON.stringify({
            current_revision: 1,
            entries: [
              {
                id: 'snap-auto-1',
                revision: 1,
                conversation_id: 'conv-named',
                turn_id: 'turn-auto-1',
                label: '轮次前自动快照',
                created_at_ms: baseTime,
                file_count: 1,
                total_bytes: 12,
                skipped_count: 0,
                skipped_paths: [],
                is_pre_restore_backup: false,
                trigger: 'auto_pre_turn',
              },
            ],
          }),
          { status: 200 },
        );
      }
      if (url.endsWith('/time-travel/snapshot')) {
        return new Response(
          JSON.stringify({
            current_revision: 2,
            entry: {
              id: 'snap-2',
              revision: 2,
              conversation_id: 'conv-named',
              turn_id: 'manual',
              label: '检查点',
              created_at_ms: baseTime,
              file_count: 1,
              total_bytes: 12,
              skipped_count: 0,
              skipped_paths: [],
              is_pre_restore_backup: false,
              trigger: 'manual',
            },
          }),
          { status: 201 },
        );
      }
      if (url.endsWith('/time-travel/preview')) {
        return new Response(
          JSON.stringify({
            target_snapshot_id: 'snap-2',
            target_revision: 2,
            current_revision: 2,
            to_restore: [],
            to_create: [],
            to_delete: [],
            unchanged_count: 1,
            skipped_paths: [],
            concurrent_activity_warning: null,
            workspace_fingerprint: 'fp-abc123',
          }),
          { status: 200 },
        );
      }
      return new Response(
        JSON.stringify({
          backup_snapshot_id: 'snap-3',
          restored_files: [],
          created_files: [],
          deleted_files: [],
          new_revision: 3,
        }),
        { status: 200 },
      );
    });

    const scoped = new ApiClient('secret-tok', transport).forConversation('proj-named', 'conv-named');
    const listed = await scoped.listTimeTravel('proj-named');
    expect(listed.entries[0]?.trigger).toBe('auto_pre_turn');
    const captured = await scoped.captureTimeTravelSnapshot('proj-named', {
      label: '检查点',
      conversationId: 'conv-named',
    });
    expect(captured.entry.trigger).toBe('manual');
    const preview = await scoped.previewTimeTravelRestore('proj-named', 'snap-2', 'conv-named');
    expect(preview.workspaceFingerprint).toBe('fp-abc123');
    await scoped.applyTimeTravelRestore(
      'proj-named',
      {
        targetSnapshotId: 'snap-2',
        expectedRevision: 2,
        activeOtherConversations: [],
        allowWithActiveConversations: false,
        deleteExtraFiles: false,
        expectedWorkspaceFingerprint: preview.workspaceFingerprint,
      },
      'conv-named',
    );

    expect(urls).toEqual([
      '/api/v1/projects/proj-named/time-travel',
      '/api/v1/projects/proj-named/time-travel/snapshot',
      '/api/v1/projects/proj-named/time-travel/preview',
      '/api/v1/projects/proj-named/time-travel/restore',
    ]);
    expect(bodies[3]).toMatchObject({ expected_workspace_fingerprint: 'fp-abc123' });
  });
});
