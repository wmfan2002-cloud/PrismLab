import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import {
  WorkspaceGitPanel,
  type WorkspaceGitApi,
  type WorkspaceGitDiffResult,
  type WorkspaceGitStatus,
} from './WorkspaceGitPanel';

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

const HEAD_A = '1111111111111111111111111111111111111111';
const HEAD_B = '2222222222222222222222222222222222222222';

function makeGitApi(overrides: Partial<WorkspaceGitApi> = {}): WorkspaceGitApi {
  return {
    gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue({
      is_git_repo: true,
      branch: 'main',
      detached: false,
      dirty_count: 0,
      staged_count: 0,
      untracked_count: 0,
      ahead: 0,
      behind: 0,
      files: [],
    }),
    gitDiff: vi.fn<WorkspaceGitApi['gitDiff']>().mockResolvedValue({ diff: '' }),
    gitLog: vi.fn<WorkspaceGitApi['gitLog']>().mockResolvedValue({
      commits: [{ oid: HEAD_A, subject: 'initial commit' }],
    }),
    projectGitStage: vi.fn<NonNullable<WorkspaceGitApi['projectGitStage']>>().mockResolvedValue({
      action: 'stage',
      paths: [],
    }),
    projectGitCommit: vi.fn<NonNullable<WorkspaceGitApi['projectGitCommit']>>().mockResolvedValue({
      head: HEAD_B,
      summary: 'chore: update',
      branch: 'main',
    }),
    projectGitPush: vi.fn<NonNullable<WorkspaceGitApi['projectGitPush']>>().mockResolvedValue({
      head: HEAD_B,
      remote: 'origin',
      branch: 'main',
    }),
    listTimeTravel: vi
      .fn<WorkspaceGitApi['listTimeTravel']>()
      .mockResolvedValue({ currentRevision: 0, entries: [] }),
    captureTimeTravelSnapshot: vi
      .fn<WorkspaceGitApi['captureTimeTravelSnapshot']>()
      .mockRejectedValue(new Error('unused')),
    previewTimeTravelRestore: vi
      .fn<WorkspaceGitApi['previewTimeTravelRestore']>()
      .mockRejectedValue(new Error('unused')),
    applyTimeTravelRestore: vi
      .fn<WorkspaceGitApi['applyTimeTravelRestore']>()
      .mockRejectedValue(new Error('unused')),
    ...overrides,
  };
}

describe('WorkspaceGitPanel — Git Write Workflow (C4-1 / F8)', () => {
  it('supports single-file stage/unstage and deduplicated batch stage/unstage with status refresh', async () => {
    const user = userEvent.setup();
    const initialStatus: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      head: HEAD_A,
      dirty_count: 3,
      staged_count: 1,
      untracked_count: 1,
      ahead: 0,
      behind: 0,
      files: [
        { path: 'src/mixed.ts', staged: 'M', unstaged: 'M', untracked: false },
        { path: 'notes.md', staged: null, unstaged: null, untracked: true },
      ],
    };
    const afterStageAll: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      head: HEAD_A,
      dirty_count: 2,
      staged_count: 2,
      untracked_count: 0,
      ahead: 0,
      behind: 0,
      files: [
        { path: 'src/mixed.ts', staged: 'M', unstaged: null, untracked: false },
        { path: 'notes.md', staged: 'A', unstaged: null, untracked: false },
      ],
    };
    const afterUnstageOne: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      head: HEAD_A,
      dirty_count: 2,
      staged_count: 1,
      untracked_count: 1,
      ahead: 0,
      behind: 0,
      files: [
        { path: 'src/mixed.ts', staged: 'M', unstaged: null, untracked: false },
        { path: 'notes.md', staged: null, unstaged: null, untracked: true },
      ],
    };

    const gitStatus = vi
      .fn<WorkspaceGitApi['gitStatus']>()
      .mockResolvedValueOnce(initialStatus)
      .mockResolvedValueOnce(afterStageAll)
      .mockResolvedValueOnce(afterUnstageOne)
      .mockResolvedValue(initialStatus);
    const projectGitStage = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitStage']>>()
      .mockImplementation(async (_projectId, body) => body);

    const { container } = render(
      <WorkspaceGitPanel
        projectId="proj-stage"
        api={makeGitApi({ gitStatus, projectGitStage })}
        connected={true}
      />,
    );

    expect(await screen.findByText('notes.md')).toBeInTheDocument();
    expect(container.innerHTML).not.toMatch(/style=|<style/i);

    await user.click(screen.getByRole('button', { name: '全部暂存' }));
    expect(projectGitStage).toHaveBeenNthCalledWith(1, 'proj-stage', {
      action: 'stage',
      paths: ['src/mixed.ts', 'notes.md'],
    });

    await waitFor(() => {
      expect(screen.getByRole('button', { name: '提交（2）' })).toBeInTheDocument();
    });

    await user.click(screen.getByRole('button', { name: '取消暂存 notes.md' }));
    expect(projectGitStage).toHaveBeenNthCalledWith(2, 'proj-stage', {
      action: 'unstage',
      paths: ['notes.md'],
    });

    await waitFor(() => {
      expect(screen.getByRole('button', { name: '提交（1）' })).toBeInTheDocument();
    });

    await user.click(screen.getByRole('button', { name: '取消暂存 src/mixed.ts' }));
    expect(projectGitStage).toHaveBeenNthCalledWith(3, 'proj-stage', {
      action: 'unstage',
      paths: ['src/mixed.ts'],
    });
  });

  it('requires explicit two-step confirmation for commit, guards Enter, resolves head from gitLog, and never auto-pushes', async () => {
    const user = userEvent.setup();
    const dirtyStagedStatus: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'feat/git-write',
      detached: false,
      dirty_count: 1,
      staged_count: 1,
      untracked_count: 0,
      ahead: 0,
      behind: 0,
      files: [{ path: 'src/panel.tsx', staged: 'M', unstaged: null, untracked: false }],
    };
    const postCommitStatus: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'feat/git-write',
      detached: false,
      dirty_count: 0,
      staged_count: 0,
      untracked_count: 0,
      ahead: 1,
      behind: 0,
      files: [],
    };

    const gitStatus = vi
      .fn<WorkspaceGitApi['gitStatus']>()
      .mockResolvedValueOnce(dirtyStagedStatus)
      .mockResolvedValueOnce(postCommitStatus);
    const projectGitCommit = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitCommit']>>()
      .mockResolvedValue({
        head: HEAD_B,
        summary: 'feat: wire git write ui',
        branch: 'feat/git-write',
      });
    const projectGitPush = vi.fn<NonNullable<WorkspaceGitApi['projectGitPush']>>();

    render(
      <WorkspaceGitPanel
        projectId="proj-commit"
        api={makeGitApi({ gitStatus, projectGitCommit, projectGitPush })}
        connected={true}
      />,
    );

    const textarea = await screen.findByPlaceholderText('输入提交说明…');
    await user.type(textarea, 'feat: wire git write ui{enter}with confirmation');
    expect(projectGitCommit).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: '提交（1）' }));
    expect(projectGitCommit).not.toHaveBeenCalled();
    expect(screen.getByRole('region', { name: '确认提交' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '确认提交' }));

    expect(projectGitCommit).toHaveBeenCalledTimes(1);
    expect(projectGitCommit).toHaveBeenCalledWith('proj-commit', {
      message: 'feat: wire git write ui\nwith confirmation',
      expected_head: HEAD_A,
      confirm: true,
    });
    expect(projectGitPush).not.toHaveBeenCalled();

    expect(await screen.findByText('没有未提交的变更')).toBeInTheDocument();
    expect(screen.getByText(/已创建提交 2222222/)).toBeInTheDocument();

    // Commit receipt's new HEAD_B is preserved for immediate push confirmation.
    const pushBtn = screen.getByRole('button', { name: '推送到远端' });
    expect(pushBtn).toBeEnabled();
    await user.click(pushBtn);
    await user.click(screen.getByRole('button', { name: '确认推送' }));
    expect(projectGitPush).toHaveBeenCalledWith('proj-commit', {
      expected_head: HEAD_B,
      confirm: true,
    });
  });

  it('disables push when ahead is 0 without upstream or head missing, and enables push with upstream', async () => {
    const user = userEvent.setup();
    const apiNoAhead = makeGitApi({
      gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue({
        is_git_repo: true,
        branch: 'main',
        head: HEAD_A,
        ahead: 0,
        behind: 0,
        files: [],
      }),
    });

    const { rerender } = render(
      <WorkspaceGitPanel projectId="proj-push-1" api={apiNoAhead} connected={true} />,
    );
    expect(await screen.findByRole('button', { name: '推送到远端' })).toBeDisabled();

    const projectGitPush = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitPush']>>()
      .mockResolvedValue({ head: HEAD_A, remote: 'origin', branch: 'main' });
    const apiWithUpstream = makeGitApi({
      gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue({
        is_git_repo: true,
        branch: 'main',
        head: HEAD_A,
        upstream: 'origin/main',
        ahead: 2,
        behind: 0,
        files: [],
      }),
      projectGitPush,
    });

    rerender(<WorkspaceGitPanel projectId="proj-push-2" api={apiWithUpstream} connected={true} />);
    const pushButton = await screen.findByRole('button', { name: '推送到远端' });
    expect(pushButton).toBeEnabled();

    await user.click(pushButton);
    expect(projectGitPush).not.toHaveBeenCalled();
    expect(screen.getByRole('region', { name: '确认推送' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '确认推送' }));
    expect(projectGitPush).toHaveBeenCalledWith('proj-push-2', {
      expected_head: HEAD_A,
      confirm: true,
    });
    expect(await screen.findByText(/已推送到 origin\/main/)).toBeInTheDocument();
  });

  it('shows conflict recovery notice with refresh action on HTTP 409 git_head_changed while preserving commit draft', async () => {
    const user = userEvent.setup();
    const dirtyStatus: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      head: HEAD_A,
      dirty_count: 1,
      staged_count: 1,
      files: [{ path: 'README.md', staged: 'M', unstaged: null, untracked: false }],
    };
    const refreshedStatus: WorkspaceGitStatus = {
      ...dirtyStatus,
      head: HEAD_B,
    };

    const gitStatus = vi
      .fn<WorkspaceGitApi['gitStatus']>()
      .mockResolvedValueOnce(dirtyStatus)
      .mockResolvedValueOnce(refreshedStatus);
    const projectGitCommit = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitCommit']>>()
      .mockRejectedValueOnce(new ApiError('git_head_changed', '提交基准 HEAD 已变化', 409));

    render(
      <WorkspaceGitPanel
        projectId="proj-409"
        api={makeGitApi({ gitStatus, projectGitCommit })}
        connected={true}
      />,
    );

    const textarea = await screen.findByPlaceholderText('输入提交说明…');
    await user.type(textarea, 'fix: keep my draft');
    await user.click(screen.getByRole('button', { name: '提交（1）' }));
    await user.click(screen.getByRole('button', { name: '确认提交' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('Git 状态已变化，请刷新后重试。');
    expect(textarea).toHaveValue('fix: keep my draft');

    await user.click(screen.getByRole('button', { name: '刷新状态' }));
    await waitFor(() => {
      expect(gitStatus).toHaveBeenCalledTimes(2);
    });
    expect(screen.queryByText('Git 状态已变化，请刷新后重试。')).not.toBeInTheDocument();
  });

  it('degrades gracefully when optional Git write methods are omitted', async () => {
    const baseOnlyApi: WorkspaceGitApi = {
      gitStatus: vi.fn<WorkspaceGitApi['gitStatus']>().mockResolvedValue({
        is_git_repo: true,
        branch: 'main',
        dirty_count: 1,
        staged_count: 1,
        files: [{ path: 'a.ts', staged: 'M', unstaged: null, untracked: false }],
      }),
      gitDiff: vi.fn<WorkspaceGitApi['gitDiff']>().mockResolvedValue({ diff: '' }),
      gitLog: vi.fn<WorkspaceGitApi['gitLog']>().mockResolvedValue({ commits: [] }),
      listTimeTravel: vi
        .fn<WorkspaceGitApi['listTimeTravel']>()
        .mockResolvedValue({ currentRevision: 0, entries: [] }),
      captureTimeTravelSnapshot: vi.fn(),
      previewTimeTravelRestore: vi.fn(),
      applyTimeTravelRestore: vi.fn(),
    };

    render(<WorkspaceGitPanel projectId="proj-readonly" api={baseOnlyApi} connected={true} />);

    expect(await screen.findByText('a.ts')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '全部暂存' })).not.toBeInTheDocument();
    expect(screen.queryByPlaceholderText('输入提交说明…')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '推送到远端' })).not.toBeInTheDocument();
  });

  it('routes projectGitStage, projectGitCommit, and projectGitPush to project-level /git/* even on conversation-scoped ApiClient', async () => {
    const urls: string[] = [];
    const bodies: unknown[] = [];
    const transport: typeof fetch = vi.fn(async (input, init) => {
      const url =
        typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      urls.push(url);
      bodies.push(init?.body ? JSON.parse(String(init.body)) : null);
      if (url.endsWith('/git/stage')) {
        return new Response(JSON.stringify({ action: 'stage', paths: ['a.ts'] }), { status: 200 });
      }
      if (url.endsWith('/git/commit')) {
        return new Response(
          JSON.stringify({ head: HEAD_B, summary: 'feat: ok', branch: 'main' }),
          { status: 200 },
        );
      }
      return new Response(
        JSON.stringify({ head: HEAD_B, remote: 'origin', branch: 'main' }),
        { status: 200 },
      );
    });

    const scoped = new ApiClient('secret-tok', transport).forConversation('proj-conv', 'conv-99');
    await scoped.projectGitStage('proj-conv', { action: 'stage', paths: ['a.ts'] });
    await scoped.projectGitCommit('proj-conv', {
      message: 'feat: ok',
      expected_head: HEAD_A,
      confirm: true,
    });
    await scoped.projectGitPush('proj-conv', { expected_head: HEAD_B, confirm: true });

    expect(urls).toEqual([
      '/api/v1/projects/proj-conv/git/stage',
      '/api/v1/projects/proj-conv/git/commit',
      '/api/v1/projects/proj-conv/git/push',
    ]);
    expect(bodies).toEqual([
      { action: 'stage', paths: ['a.ts'] },
      { message: 'feat: ok', expected_head: HEAD_A, confirm: true },
      { expected_head: HEAD_B, confirm: true },
    ]);
  });

  it('re-fetches the selected file diff after refresh and stage without blanking out, and discards stale diff responses', async () => {
    const user = userEvent.setup();
    const initialStatus: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      head: HEAD_A,
      dirty_count: 2,
      staged_count: 0,
      untracked_count: 1,
      ahead: 0,
      behind: 0,
      files: [
        { path: 'src/app.ts', staged: null, unstaged: 'M', untracked: false },
        { path: 'notes.md', staged: null, unstaged: null, untracked: true },
      ],
    };
    const afterStageOther: WorkspaceGitStatus = {
      ...initialStatus,
      staged_count: 1,
      untracked_count: 0,
      files: [
        { path: 'src/app.ts', staged: null, unstaged: 'M', untracked: false },
        { path: 'notes.md', staged: 'A', unstaged: null, untracked: false },
      ],
    };

    const gitStatus = vi
      .fn<WorkspaceGitApi['gitStatus']>()
      .mockResolvedValueOnce(initialStatus)
      .mockResolvedValueOnce(initialStatus)
      .mockResolvedValueOnce(afterStageOther);

    const staleDiff = deferred<WorkspaceGitDiffResult>();
    const gitDiff = vi
      .fn<WorkspaceGitApi['gitDiff']>()
      // 1st call: initial selection stays pending to verify stale-generation guard
      .mockReturnValueOnce(staleDiff.promise)
      // 2nd call: after manual refresh
      .mockResolvedValueOnce({
        diff: '@@ -1,1 +1,1 @@\n-const v = 1;\n+const v = 2;\n',
      })
      // 3rd call: after staging another file while src/app.ts stays selected
      .mockResolvedValueOnce({
        diff: '@@ -1,1 +1,1 @@\n-const v = 1;\n+const v = 3;\n',
      });

    const projectGitStage = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitStage']>>()
      .mockResolvedValue({ action: 'stage', paths: ['notes.md'] });

    render(
      <WorkspaceGitPanel
        projectId="proj-diff-refetch"
        api={makeGitApi({ gitStatus, gitDiff, projectGitStage })}
        connected={true}
      />,
    );

    const fileRowBtn = await screen.findByRole('button', { name: /状态 M.*app\.ts/ });
    await user.click(fileRowBtn);
    expect(gitDiff).toHaveBeenCalledTimes(1);

    // Trigger manual refresh while the first diff request is still in-flight.
    await user.click(screen.getByRole('button', { name: '刷新' }));
    const diffRegion = await screen.findByRole('region', { name: 'src/app.ts 的差异' });
    await waitFor(() => expect(diffRegion).toHaveTextContent('const v = 2;'));
    expect(screen.queryByText('没有文本差异。')).not.toBeInTheDocument();

    // Resolving the stale pre-refresh diff must NOT overwrite the refreshed diff.
    await act(async () => {
      staleDiff.resolve({ diff: '@@ -1,1 +1,1 @@\n-const v = 1;\n+const v = STALE;\n' });
    });
    expect(screen.getByRole('region', { name: 'src/app.ts 的差异' })).toHaveTextContent('const v = 2;');
    expect(screen.getByRole('region', { name: 'src/app.ts 的差异' })).not.toHaveTextContent('STALE');

    // Stage an unrelated file; src/app.ts remains selected and re-fetches its diff cleanly.
    await user.click(screen.getByRole('button', { name: '暂存 notes.md' }));
    await waitFor(() =>
      expect(screen.getByRole('region', { name: 'src/app.ts 的差异' })).toHaveTextContent('const v = 3;'),
    );
    expect(screen.queryByText('没有文本差异。')).not.toBeInTheDocument();
    expect(gitDiff).toHaveBeenCalledTimes(3);
  });

  it('discards stale stage/commit/push write callbacks when projectId changes mid-flight', async () => {
    const user = userEvent.setup();
    const statusA: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'main',
      head: HEAD_A,
      upstream: 'origin/main',
      dirty_count: 2,
      staged_count: 1,
      ahead: 1,
      behind: 0,
      files: [
        { path: 'a.ts', staged: 'M', unstaged: null, untracked: false },
        { path: 'b.ts', staged: null, unstaged: 'M', untracked: false },
      ],
    };
    const statusB: WorkspaceGitStatus = {
      is_git_repo: true,
      branch: 'feat/b',
      head: HEAD_B,
      upstream: 'origin/feat/b',
      dirty_count: 1,
      staged_count: 1,
      ahead: 1,
      behind: 0,
      files: [{ path: 'b.ts', staged: 'M', unstaged: null, untracked: false }],
    };

    const gitStatus = vi.fn<WorkspaceGitApi['gitStatus']>(async id => (id === 'proj-a' ? statusA : statusB));
    const pendingCommit = deferred<{ head: string; summary: string; branch: string }>();
    const projectGitCommit = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitCommit']>>()
      .mockReturnValueOnce(pendingCommit.promise);
    const pendingStage = deferred<{ action: 'stage' | 'unstage'; paths: string[] }>();
    const projectGitStage = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitStage']>>()
      .mockReturnValueOnce(pendingStage.promise);
    const pendingPush = deferred<{ head: string; remote: string; branch: string }>();
    const projectGitPush = vi
      .fn<NonNullable<WorkspaceGitApi['projectGitPush']>>()
      .mockReturnValueOnce(pendingPush.promise);

    const api = makeGitApi({ gitStatus, projectGitCommit, projectGitStage, projectGitPush });
    const { rerender } = render(<WorkspaceGitPanel projectId="proj-a" api={api} connected={true} />);

    // 1. Start a commit in proj-a, then switch to proj-b before it resolves.
    const textareaA = await screen.findByPlaceholderText('输入提交说明…');
    await user.type(textareaA, 'proj-a commit');
    await user.click(screen.getByRole('button', { name: '提交（1）' }));
    await user.click(screen.getByRole('button', { name: '确认提交' }));
    expect(projectGitCommit).toHaveBeenCalledTimes(1);

    rerender(<WorkspaceGitPanel projectId="proj-b" api={api} connected={true} />);
    const textareaB = await screen.findByPlaceholderText('输入提交说明…');
    await waitFor(() => expect(screen.getByText('feat/b')).toBeInTheDocument());
    await user.type(textareaB, 'proj-b unsent draft');

    await act(async () => {
      pendingCommit.resolve({ head: '9999999999999999999999999999999999999999', summary: 'proj-a commit', branch: 'main' });
    });

    // proj-b draft, head, and notices must remain uncorrupted by proj-a's late commit callback.
    expect(textareaB).toHaveValue('proj-b unsent draft');
    expect(screen.queryByText(/已创建提交 9999999/)).not.toBeInTheDocument();
    expect(screen.getByText('feat/b · 2222222')).toBeInTheDocument();

    // 2. Start a stage action in proj-b, switch back to proj-a, and reject the stale stage promise.
    await user.click(screen.getByRole('button', { name: '取消暂存 b.ts' }));
    expect(projectGitStage).toHaveBeenCalledTimes(1);

    rerender(<WorkspaceGitPanel projectId="proj-a" api={api} connected={true} />);
    await waitFor(() => expect(screen.getByText('a.ts')).toBeInTheDocument());

    await act(async () => {
      pendingStage.reject(new ApiError('stage_failed', 'stale proj-b stage failure', 500));
    });
    expect(screen.queryByText('stale proj-b stage failure')).not.toBeInTheDocument();

    // 3. Start a push in proj-a, switch to proj-b, and resolve the stale push promise.
    await user.click(screen.getByRole('button', { name: '推送到远端' }));
    await user.click(screen.getByRole('button', { name: '确认推送' }));
    expect(projectGitPush).toHaveBeenCalledTimes(1);

    rerender(<WorkspaceGitPanel projectId="proj-b" api={api} connected={true} />);
    await waitFor(() => expect(screen.getByText('feat/b')).toBeInTheDocument());

    await act(async () => {
      pendingPush.resolve({ head: HEAD_A, remote: 'origin', branch: 'main' });
    });
    expect(screen.queryByText(/已推送到 origin\/main/)).not.toBeInTheDocument();
  });
});
