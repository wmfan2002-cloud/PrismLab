import { useRef, useState } from 'react';
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ComposerQueue from './ComposerQueue';
import WorkerComposer from './WorkerComposer';
import type { QueuedDraft } from './useComposerQueue';
import type { CommandState } from './useCommand';
import { useWorkerQueue, type WorkerQueuedItem } from './useWorkerQueue';

function makeIdleCommand(): CommandState {
  return {
    execute: vi.fn() as unknown as CommandState['execute'],
    retry: vi.fn(async () => {}),
    clear: vi.fn(),
    busy: false,
    error: null,
    uncertain: false,
    locked: false,
    conflict: false,
  };
}

function QueueHarness({ scopeKey }: { scopeKey: string }) {
  const queue = useWorkerQueue(scopeKey);
  const [text, setText] = useState('');

  return (
    <div>
      <input
        aria-label="草稿输入"
        value={text}
        onChange={event => setText(event.target.value)}
      />
      <button type="button" onClick={() => queue.add(text)}>
        入队
      </button>
      <button type="button" onClick={() => queue.setPaused(!queue.paused)}>
        {queue.paused ? '恢复' : '暂停'}
      </button>
      <button type="button" onClick={() => queue.clear()}>
        清空
      </button>
      <span data-testid="paused">{String(queue.paused)}</span>
      <span data-testid="count">{queue.items.length}</span>
      <ul>
        {queue.items.map(item => (
          <li key={item.id}>
            <span>{item.text}</span>
            <button type="button" onClick={() => queue.update(item.id, `${item.text}-已修改`)}>
              更新:{item.id}
            </button>
            <button type="button" onClick={() => queue.remove(item.id)}>
              删除:{item.id}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

function WorkerComposerHarness({
  scopeKey,
  isLiveRunning,
  currentTargetAvailable = false,
  onSendDirect,
  onSendQueuedNow,
}: {
  scopeKey: string;
  isLiveRunning: boolean;
  currentTargetAvailable?: boolean;
  onSendDirect: (text: string) => void;
  onSendQueuedNow?: (item: WorkerQueuedItem) => void;
}) {
  const queue = useWorkerQueue(scopeKey);
  const [draft, setDraft] = useState('');
  const [editingQueuedId, setEditingQueuedId] = useState<string | null>(null);
  const stashedRef = useRef<string | null>(null);

  const editingQueuedIndex = editingQueuedId
    ? (() => {
        const index = queue.items.findIndex(item => item.id === editingQueuedId);
        return index >= 0 ? index : undefined;
      })()
    : undefined;

  function handleSend() {
    if (editingQueuedId) {
      if (!draft.trim()) return;
      queue.update(editingQueuedId, draft.trim());
      setEditingQueuedId(null);
      setDraft(stashedRef.current ?? '');
      stashedRef.current = null;
      return;
    }
    const trimmed = draft.trim();
    if (!trimmed) return;
    if (isLiveRunning) {
      queue.add(trimmed);
      setDraft('');
      return;
    }
    onSendDirect(trimmed);
    setDraft('');
  }

  return (
    <WorkerComposer
      draftScope={JSON.stringify(['p1', 'c1'])}
      draftKey={JSON.stringify(['t1', 'r1'])}
      showComposer
      canMessage
      connected
      draftsReady
      draft={draft}
      onDraftChange={setDraft}
      onFocusChange={vi.fn()}
      currentTargetAvailable={currentTargetAvailable}
      onSend={handleSend}
      sendBusy={false}
      sendLocked={false}
      sendConflict={false}
      sendCommand={makeIdleCommand()}
      onReview={vi.fn(async () => {})}
      blockedReason={null}
      sent={false}
      isLiveRunning={isLiveRunning}
      queuedItems={queue.items}
      queuePaused={queue.paused}
      editingQueuedIndex={editingQueuedIndex}
      onCancelEditQueued={() => {
        setEditingQueuedId(null);
        setDraft(stashedRef.current ?? '');
        stashedRef.current = null;
      }}
      onEditQueued={item => {
        stashedRef.current = draft;
        setEditingQueuedId(item.id);
        setDraft(item.text);
      }}
      onRemoveQueued={queue.remove}
      onSendQueuedNow={onSendQueuedNow}
      onToggleQueuePaused={() => queue.setPaused(!queue.paused)}
    />
  );
}

afterEach(() => {
  cleanup();
});

describe('useWorkerQueue', () => {
  it('supports adding, trimming, pausing/resuming, editing, and removing queued drafts', () => {
    const key = 'proj-ops:task-1:run-1';
    render(<QueueHarness scopeKey={key} />);

    const input = screen.getByLabelText('草稿输入');
    fireEvent.change(input, { target: { value: '   ' } });
    fireEvent.click(screen.getByRole('button', { name: '入队' }));
    expect(screen.getByTestId('count')).toHaveTextContent('0');

    // Pausing an empty queue remains false.
    fireEvent.click(screen.getByRole('button', { name: '暂停' }));
    expect(screen.getByTestId('paused')).toHaveTextContent('false');

    fireEvent.change(input, { target: { value: '  第一条跟进  ' } });
    fireEvent.click(screen.getByRole('button', { name: '入队' }));
    fireEvent.change(input, { target: { value: '第二条跟进' } });
    fireEvent.click(screen.getByRole('button', { name: '入队' }));
    expect(screen.getByTestId('count')).toHaveTextContent('2');
    expect(screen.getByText('第一条跟进')).toBeVisible();
    expect(screen.getByText('第二条跟进')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '暂停' }));
    expect(screen.getByTestId('paused')).toHaveTextContent('true');
    fireEvent.click(screen.getByRole('button', { name: '恢复' }));
    expect(screen.getByTestId('paused')).toHaveTextContent('false');

    fireEvent.click(screen.getByRole('button', { name: '暂停' }));
    expect(screen.getByTestId('paused')).toHaveTextContent('true');

    const editButtons = screen.getAllByRole('button', { name: /^更新:/ });
    fireEvent.click(editButtons[0]);
    expect(screen.getByText('第一条跟进-已修改')).toBeVisible();

    const removeButtons = screen.getAllByRole('button', { name: /^删除:/ });
    fireEvent.click(removeButtons[0]);
    expect(screen.getByTestId('count')).toHaveTextContent('1');
    expect(screen.queryByText('第一条跟进-已修改')).not.toBeInTheDocument();
    expect(screen.getByTestId('paused')).toHaveTextContent('true');

    // Removing the last item clears the paused flag as well.
    fireEvent.click(screen.getByRole('button', { name: /^删除:/ }));
    expect(screen.getByTestId('count')).toHaveTextContent('0');
    expect(screen.getByTestId('paused')).toHaveTextContent('false');
  });

  it('persists queued items across unmount/remount for the same scope key and isolates across different keys', () => {
    const scopeA = 'proj-persist:task-a:run-1';
    const scopeB = 'proj-persist:task-a:run-2';

    const viewA = render(<QueueHarness scopeKey={scopeA} />);
    fireEvent.change(screen.getByLabelText('草稿输入'), { target: { value: '持久化的队列消息' } });
    fireEvent.click(screen.getByRole('button', { name: '入队' }));
    fireEvent.click(screen.getByRole('button', { name: '暂停' }));
    expect(screen.getByText('持久化的队列消息')).toBeVisible();
    viewA.unmount();

    // Different scope key is completely isolated.
    const viewB = render(<QueueHarness scopeKey={scopeB} />);
    expect(screen.getByTestId('count')).toHaveTextContent('0');
    expect(screen.getByTestId('paused')).toHaveTextContent('false');
    expect(screen.queryByText('持久化的队列消息')).not.toBeInTheDocument();
    viewB.unmount();

    // Remounting the original scope key restores both items and paused state.
    render(<QueueHarness scopeKey={scopeA} />);
    expect(screen.getByTestId('count')).toHaveTextContent('1');
    expect(screen.getByTestId('paused')).toHaveTextContent('true');
    expect(screen.getByText('持久化的队列消息')).toBeVisible();
  });
});

describe('WorkerComposer queueing behavior', () => {
  it('enqueues on Enter and submit click while running without calling direct send, and supports pause/edit/remove/steer', () => {
    const scopeKey = 'proj-wc:task-1:run-live';
    const onSendDirect = vi.fn();
    const onSendQueuedNow = vi.fn();

    const view = render(
      <WorkerComposerHarness
        scopeKey={scopeKey}
        isLiveRunning
        currentTargetAvailable={false}
        onSendDirect={onSendDirect}
        onSendQueuedNow={onSendQueuedNow}
      />,
    );

    const textarea = screen.getByLabelText('给执行者补充信息');
    expect(textarea).toHaveAttribute('placeholder', '执行中：输入内容按 Enter 加入待发送区，可再决定立即发送或等待…');
    const submitBtn = screen.getByRole('button', { name: '发送补充信息' });
    expect(submitBtn).toHaveAttribute('title', '加入待发送区（Enter）');

    // Pressing Enter while running enqueues instead of direct send.
    fireEvent.change(textarea, { target: { value: '第一条执行中补充' } });
    fireEvent.keyDown(textarea, { key: 'Enter', shiftKey: false });
    expect(onSendDirect).not.toHaveBeenCalled();
    expect(textarea).toHaveValue('');

    const queueDock = screen.getByRole('region', { name: '待发送给执行者的消息' });
    expect(within(queueDock).getByText('1 条待发送')).toBeVisible();
    expect(within(queueDock).getByRole('status')).toHaveTextContent('本轮结束后自动发送');
    expect(within(queueDock).getByText('第一条执行中补充')).toBeVisible();

    // Shift+Enter inserts newline / does not enqueue.
    fireEvent.change(textarea, { target: { value: '第二条准备中' } });
    fireEvent.keyDown(textarea, { key: 'Enter', shiftKey: true });
    expect(within(queueDock).getByText('1 条待发送')).toBeVisible();

    // Clicking submit button also enqueues while running.
    fireEvent.click(submitBtn);
    expect(onSendDirect).not.toHaveBeenCalled();
    expect(within(queueDock).getByText('2 条待发送')).toBeVisible();

    // Pause / resume queue.
    fireEvent.click(within(queueDock).getByRole('button', { name: '暂停' }));
    expect(within(queueDock).getByRole('status')).toHaveTextContent('已暂停');
    fireEvent.click(within(queueDock).getByRole('button', { name: '恢复' }));
    expect(within(queueDock).getByRole('status')).toHaveTextContent('本轮结束后自动发送');

    // Edit queued item while preserving stashed composer draft, then cancel and save.
    fireEvent.change(textarea, { target: { value: '未发出的原草稿' } });
    fireEvent.click(within(queueDock).getByRole('button', { name: '编辑第 1 条待发送消息' }));
    expect(screen.getByText('正在编辑第 1 条待发送消息')).toBeVisible();
    expect(textarea).toHaveValue('第一条执行中补充');
    fireEvent.change(textarea, { target: { value: '放弃的编辑' } });
    fireEvent.click(screen.getByRole('button', { name: '取消编辑' }));
    expect(textarea).toHaveValue('未发出的原草稿');
    expect(within(queueDock).getByText('第一条执行中补充')).toBeVisible();

    fireEvent.click(within(queueDock).getByRole('button', { name: '编辑第 1 条待发送消息' }));
    fireEvent.change(textarea, { target: { value: '保存后的补充' } });
    fireEvent.keyDown(textarea, { key: 'Enter' });
    expect(textarea).toHaveValue('未发出的原草稿');
    expect(within(queueDock).getByText('保存后的补充')).toBeVisible();

    // Immediate steer button disabled when currentTargetAvailable=false, enabled when true.
    const steerBtn = within(queueDock).getByRole('button', { name: '立即发送第 1 条待发送消息' });
    expect(steerBtn).toBeDisabled();

    view.rerender(
      <WorkerComposerHarness
        scopeKey={scopeKey}
        isLiveRunning
        currentTargetAvailable
        onSendDirect={onSendDirect}
        onSendQueuedNow={onSendQueuedNow}
      />,
    );
    const enabledSteerBtn = within(screen.getByRole('region', { name: '待发送给执行者的消息' }))
      .getByRole('button', { name: '立即发送第 1 条待发送消息' });
    expect(enabledSteerBtn).toBeEnabled();
    fireEvent.click(enabledSteerBtn);
    expect(onSendQueuedNow).toHaveBeenCalledWith(expect.objectContaining({ text: '保存后的补充' }));

    // Remove queued item.
    fireEvent.click(screen.getByRole('button', { name: '移除第 2 条待发送消息' }));
    expect(screen.getByText('1 条待发送')).toBeVisible();
  });

  it('sends directly on Enter when idle (isLiveRunning = false)', () => {
    const scopeKey = 'proj-wc:task-1:run-idle';
    const onSendDirect = vi.fn();

    render(
      <WorkerComposerHarness
        scopeKey={scopeKey}
        isLiveRunning={false}
        onSendDirect={onSendDirect}
      />,
    );

    const textarea = screen.getByLabelText('给执行者补充信息');
    expect(textarea).toHaveAttribute('placeholder', '给此执行者发送补充指令或材料…（Enter 发送）');
    expect(screen.getByRole('button', { name: '发送补充信息' })).toHaveAttribute('title', '发送补充信息（Enter）');

    fireEvent.change(textarea, { target: { value: '立即执行的指令' } });
    fireEvent.keyDown(textarea, { key: 'Enter' });

    expect(onSendDirect).toHaveBeenCalledOnce();
    expect(onSendDirect).toHaveBeenCalledWith('立即执行的指令');
    expect(screen.queryByRole('region', { name: '待发送给执行者的消息' })).not.toBeInTheDocument();
  });

  it('respects IME composition and disabled state before calling onSend', () => {
    const onSend = vi.fn();
    render(
      <WorkerComposer
        draftScope="scope-direct"
        draftKey="key-direct"
        showComposer
        canMessage
        connected
        draftsReady
        draft="输入中内容"
        onDraftChange={vi.fn()}
        onFocusChange={vi.fn()}
        currentTargetAvailable={false}
        onSend={onSend}
        sendBusy={false}
        sendLocked={false}
        sendConflict={false}
        sendCommand={makeIdleCommand()}
        onReview={vi.fn(async () => {})}
        blockedReason={null}
        sent={false}
        isLiveRunning={false}
      />,
    );

    const textarea = screen.getByLabelText('给执行者补充信息');
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 229 });
    expect(onSend).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: 'Enter' });
    expect(onSend).toHaveBeenCalledOnce();
  });

  it('unifies the bottom-right Running/Stop circle while idle running, reveals Send on typing, and shows model/effort/context cleanly with zero inline styles', () => {
    const onStop = vi.fn();
    const onChooseModel = vi.fn();
    const baseProps = {
      draftScope: 'scope-stop',
      draftKey: 'key-stop',
      showComposer: true,
      canMessage: true,
      connected: true,
      draftsReady: true,
      onDraftChange: vi.fn(),
      onFocusChange: vi.fn(),
      currentTargetAvailable: false,
      onSend: vi.fn(),
      sendBusy: false,
      sendLocked: false,
      sendConflict: false,
      sendCommand: makeIdleCommand(),
      onReview: vi.fn(async () => {}),
      blockedReason: null,
      sent: false,
      isLiveRunning: true,
      canStop: true,
      onStop,
      modelLabel: 'anthropic/claude-sonnet-4-5',
      canChooseModel: true,
      onChooseModel,
      instanceRuntime: 'claude',
      reasoningEffort: 'high',
      contextUsage: { used_tokens: 40000, window_tokens: 200000, observed_at_ms: null },
    };

    const { container, rerender } = render(<WorkerComposer {...baseProps} draft="" />);

    // Idle while running: single Running/Stop circle on the right, Send arrow hidden until user types.
    const stopBtn = screen.getByRole('button', { name: '停止执行' });
    expect(stopBtn).toHaveAttribute('data-running', 'true');
    expect(screen.queryByRole('button', { name: '发送补充信息' })).not.toBeInTheDocument();

    // Sleek studio toolbar: agent avatar + short model name, effort badge, circular context ring, zero boilerplate noise.
    const modelBtn = screen.getByRole('button', { name: '切换执行者模型：Claude sonnet 4 5' });
    expect(modelBtn.querySelector('[data-runtime="claude"]')).not.toBeNull();
    expect(screen.getByText('high')).toBeVisible();
    expect(screen.getByLabelText('上下文 20%')).toBeVisible();
    expect(screen.queryByRole('button', { name: '清空' })).not.toBeInTheDocument();
    expect(screen.queryByText(/完成后将随结果同步给主控/)).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();

    // Typing a follow-up reveals Send cleanly beside Stop.
    rerender(<WorkerComposer {...baseProps} draft="请顺便核对边界条件" />);
    expect(screen.getByRole('button', { name: '停止执行' })).toBeVisible();
    expect(screen.getByRole('button', { name: '发送补充信息' })).toBeEnabled();

    fireEvent.click(screen.getByRole('button', { name: '停止执行' }));
    expect(onStop).toHaveBeenCalledOnce();
    expect(container.querySelector('[style]')).toBeNull();
  });
});

describe('ComposerQueue', () => {
  it('renders queued items and dispatches pause, resume, edit, steer, and remove callbacks', () => {
    const items: QueuedDraft[] = [
      { id: 'q-1', text: '主控排队消息', afterTurn: 'turn-1' },
    ];
    const onPause = vi.fn();
    const onResume = vi.fn();
    const onEdit = vi.fn();
    const onRemove = vi.fn();
    const onSend = vi.fn();
    const onSteerNow = vi.fn();

    const { rerender } = render(
      <ComposerQueue
        items={items}
        hold={null}
        disabled={false}
        canRelease={false}
        canSteerNow
        canResume
        waitingForTurn
        onEdit={onEdit}
        onRemove={onRemove}
        onResume={onResume}
        onPause={onPause}
        onSend={onSend}
        onSteerNow={onSteerNow}
      />,
    );

    const region = screen.getByRole('region', { name: '待发送草稿' });
    expect(within(region).getByText('1 条待发送')).toBeVisible();
    fireEvent.click(within(region).getByRole('button', { name: '暂停队列' }));
    expect(onPause).toHaveBeenCalledOnce();

    fireEvent.click(within(region).getByRole('button', { name: '发送第 1 条待发送草稿' }));
    expect(onSteerNow).toHaveBeenCalledWith(items[0]);

    fireEvent.click(within(region).getByRole('button', { name: '编辑第 1 条待发送草稿' }));
    expect(onEdit).toHaveBeenCalledWith(items[0]);

    fireEvent.click(within(region).getByRole('button', { name: '移除第 1 条待发送草稿' }));
    expect(onRemove).toHaveBeenCalledWith('q-1');

    rerender(
      <ComposerQueue
        items={items}
        hold="已手动暂停队列"
        disabled={false}
        canRelease
        canSteerNow
        canResume
        waitingForTurn
        onEdit={onEdit}
        onRemove={onRemove}
        onResume={onResume}
        onPause={onPause}
        onSend={onSend}
        onSteerNow={onSteerNow}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: '恢复自动发送' }));
    expect(onResume).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '发送第 1 条待发送草稿' }));
    expect(onSend).toHaveBeenCalledWith(items[0]);
  });
});
