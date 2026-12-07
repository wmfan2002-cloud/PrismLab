import { fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { EvidenceContext } from '../evidence/context';
import { clearObservedMaterialMeta } from '../evidence/readerEvidence';
import type { MaterialEvidenceRef } from '../evidence/types';
import { instances } from '../test/chatFixtures';
import { structuredMessages } from '../test/structuredMessages';
import MessageView from './MessageView';
import type { Message } from './types';

afterEach(() => {
  clearObservedMaterialMeta();
});

function message(overrides: Partial<Message> = {}): Message {
  return { id: 'message-one', sequence: '1', author: 'coordinator', instance_id: 'claude-one', task_id: null, run_id: null, kind: 'text', text: '普通主控消息', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 'turn-one', ...overrides };
}
describe('shared read-only message presentation', () => {
  it('offers registered outputs only for recognized submissions with both task and run metadata', () => {
    const record = structuredMessages.find(item => item.kind === 'submission')!; const open = vi.fn();
    const view = render(<MessageView message={record} instances={instances} onOpenOutputs={open}/>);
    fireEvent.click(screen.getByRole('button', { name: '查看运行成果' })); expect(open).toHaveBeenCalledOnce();
    expect(screen.getByText('synthetic-qa-notes.md')).toBeVisible(); expect(screen.queryByRole('link')).not.toBeInTheDocument();
    for (const change of [{ run_id: null }, { task_id: null }, { author: 'user' as const }, { display_text: null }, { kind: 'text' as const }]) {
      view.rerender(<MessageView message={{ ...record, ...change }} instances={instances} onOpenOutputs={open}/>);
      expect(screen.queryByRole('button', { name: '查看运行成果' })).not.toBeInTheDocument();
    }
  });
  it('uses the recorded runtime brand independently of the agent role', () => {
    const { container, rerender } = render(<MessageView message={message({ author: 'executor', instance_id: 'claude-one' })} instances={instances}/>);
    expect(container.querySelector('.message-avatar')).toHaveAttribute('data-runtime', 'claude');
    expect(screen.getByText('执行者')).toBeVisible();
    rerender(<MessageView message={message({ author: 'coordinator', instance_id: 'codex-one' })} instances={instances}/>);
    expect(container.querySelector('.message-avatar')).toHaveAttribute('data-runtime', 'codex');
    expect(screen.getByText('主控')).toBeVisible();
    expect(container.querySelector('.agent-avatar [style]')).toBeNull();
  });
  it('consumes the real production kinds for dispatch, question, submission, and all feedback facts', () => {
    const { container } = render(<>{structuredMessages.map(entry => <MessageView key={entry.id} message={entry} instances={instances}/>)}</>);
    expect(structuredMessages[0].kind).toBe('text'); expect([...container.querySelectorAll('.message-content.plain-text > p')].map(element => element.textContent)).toEqual(structuredMessages.filter(entry => entry.kind !== 'submission' && entry.id !== 'assignment').map(entry => entry.display_text));
    const assignment = screen.getByRole('article', { name: /任务派发 · r1：/ }); expect(assignment).toHaveTextContent('【合成 QA】核对任务提交与结果回流');
    fireEvent.click(within(assignment).getByRole('button', { name: /任务派发 · r1：/ })); expect(assignment).toHaveTextContent('仅合成 QA 工作区，不读写个人配置、不调用真实模型');
    const result = screen.getByRole('region', { name: '提交结果 · r1' }); expect(result).toHaveTextContent('【合成 QA】结果回流样例已提交，等待主控验收。'); expect(result).toHaveTextContent('产物'); expect(result).toHaveTextContent('检查'); expect(result).toHaveTextContent('未完成项');
    expect(container.querySelectorAll('.chat-event')).toHaveLength(5); expect(container.querySelectorAll('.chat-message')).toHaveLength(1); expect(container.querySelectorAll('.task-line')).toHaveLength(2);
    for (const entry of structuredMessages) expect(container.textContent).not.toContain(entry.text);
    expect(screen.getByText('原生进程已退出：成功')).toBeVisible(); expect(screen.queryByText('任务已完成')).not.toBeInTheDocument();
  });
  it('shows a server display projection as plain text without modifying the original record', () => {
    const original = '{"summary":"<script>unsafe</script>","applied":true}';
    const entry = message({ kind: 'submission', author: 'executor', text: original, display_text: '提交摘要：<script>unsafe</script>\n产物：![图](https://remote.invalid/image.png)\n[动作](/api/v1/projects)' });
    const { container } = render(<MessageView message={entry} instances={instances}/>);
    expect(screen.getByText(/提交摘要：<script>unsafe/)).toBeVisible(); expect(container.querySelector('script')).toBeNull(); expect(container.querySelector('.message-content img')).toBeNull(); expect(screen.queryByRole('link')).not.toBeInTheDocument(); expect(screen.getAllByRole('button').map(button => button.getAttribute('aria-label'))).toEqual(['复制消息']);
    expect(screen.queryByText(original)).not.toBeInTheDocument(); expect(entry.text).toBe(original);
  });
  it.each([
    { kind: 'text' as const, text: '{"requirements":{"goal":"只是讨论一个JSON示例"},"task":"pretend-task","run":"pretend-run","revision":1}' },
    { kind: 'status' as const, text: '{"RecordFact":{"kind":"UnknownFutureFact","run_id":"pretend-run"}}' },
    { kind: 'question' as const, text: '{"question":"缺少服务端认识的字段","unrecognized":true}' },
  ])('preserves unprojected $kind JSON rather than guessing commands or fields', ({ kind, text }) => {
    const open = vi.fn(); render(<MessageView message={message({ kind, text, display_text: null })} instances={instances} taskLabel="不可信任务名称" onOpenTask={open}/>);
    expect(screen.getByText(text)).toBeVisible(); expect(screen.queryByRole('button', { name: /查看.*任务/ })).not.toBeInTheDocument(); expect(open).not.toHaveBeenCalled();
  });
  it('uses metadata-only navigation with a readable task label and a safe unloaded-label fallback', () => {
    const open = vi.fn(); const entry = message({ task_id: 'registered-task-long-id', text: '{"task":"different-task-id"}', display_text: '已派发任务：核查实验结果' });
    const { rerender } = render(<MessageView message={entry} instances={instances} taskLabel="核查实验结果" onOpenTask={open}/>);
    fireEvent.click(screen.getByRole('button', { name: '查看任务 · 核查实验结果' })); expect(open).toHaveBeenCalledTimes(1); expect(screen.queryByText('registered-task-long-id')).not.toBeInTheDocument(); expect(screen.queryByText('different-task-id')).not.toBeInTheDocument();
    rerender(<MessageView message={entry} instances={instances} onOpenTask={open}/>); expect(screen.getByRole('button', { name: '查看相关任务' })).toBeVisible();
  });
  it('renders status and tool records as compact events with PrismLab mark and no raw run identifier', () => {
    const { container, rerender } = render(<MessageView message={message({ kind: 'status', author: 'lab', instance_id: 'codex-one', run_id: 'run-opaque-long-id', text: '{}', display_text: '执行者已开始运行（修订 r1）。', delivery: 'reconcile', delivery_applicable: true })} instances={instances}/>);
    expect(container.querySelector('.chat-event')).not.toBeNull(); expect(container.querySelector('.message-avatar')).toBeNull();
    expect(container.querySelector('.event-marker-prism .prism.activity-icon-prism')).not.toBeNull();
    expect(container.querySelector('.event-marker svg')).toBeNull();
    expect(screen.getByText('Lab · 分析实例')).toBeVisible(); expect(screen.getByText('投递待核对')).toBeVisible(); expect(screen.queryByText('run-opaque-long-id')).not.toBeInTheDocument();
    rerender(<MessageView message={message({ kind: 'tool', author: 'lab', instance_id: null, text: '工具结束：读取文件' })} instances={instances}/>);
    expect(screen.getByText('工具结束：读取文件')).toBeVisible(); expect(container.querySelector('.chat-event')).not.toBeNull();
    expect(container.querySelector('.event-marker-prism .prism.activity-icon-prism')).not.toBeNull();
    rerender(<MessageView message={message({ kind: 'text', author: 'lab', instance_id: null, text: '系统提示正文' })} instances={instances}/>);
    expect(container.querySelector('.message-avatar-prism .prism.activity-icon-prism')).not.toBeNull();
    expect(container.querySelector('.message-avatar svg')).toBeNull();
  });
  it.each(['coordinator', 'executor'] as const)('does not label a pending %s native tool call as a finished turn', author => {
    const { container } = render(<MessageView message={message({ author, kind: 'tool', text: '工具开始：prismlab.lab_submit\n参数：{"revision":1,"summary":"核查完成"}', delivery: 'processed' })} instances={instances}/>);
    expect(screen.getByText(/工具开始：prismlab.lab_submit/)).toBeVisible(); expect(screen.queryByText('对应轮次已结束')).not.toBeInTheDocument(); expect(container.querySelector('.message-main header small')).toBeNull();
  });
  it.each(['coordinator', 'executor'] as const)('does not apply input delivery labels to %s native text', author => {
    const entry = message({ author, text: '正在整理结果', delivery: 'accepted' });
    const { container, rerender } = render(<MessageView message={entry} instances={instances}/>);
    expect(screen.getByText('正在整理结果')).toBeVisible(); expect(screen.queryByText('原生输入已确认')).not.toBeInTheDocument(); expect(container.querySelector('.message-main header small')).toBeNull();
    rerender(<MessageView message={{ ...entry, text: '整理完成', delivery: 'processed' }} instances={instances}/>);
    expect(screen.getByText('整理完成')).toBeVisible(); expect(screen.queryByText('对应轮次已结束')).not.toBeInTheDocument();
  });
  it('keeps routine delivery states quiet in metadata while surfacing real delivery alerts visibly', () => {
    const { container, rerender } = render(<MessageView message={message({ author: 'user', delivery: 'writing', delivery_applicable: true, recipient: 'claude-one' })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(screen.queryByText(/正在投递/)).not.toBeInTheDocument();
    expect(screen.getByRole('article', { name: '你的消息' })).toHaveAttribute('aria-description', '正在投递 · 发往 审查实例');
    expect(screen.getByRole('article', { name: '你的消息' })).toHaveAttribute('data-delivery-status', '正在投递 · 发往 审查实例');
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '正在投递 · 发往 审查实例');

    rerender(<MessageView message={message({ author: 'user', delivery: 'accepted', delivery_applicable: true })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(screen.queryByText('原生输入已确认')).not.toBeInTheDocument();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '原生输入已确认');

    rerender(<MessageView message={message({ author: 'user', delivery: 'processed', delivery_applicable: true })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(screen.queryByText('对应轮次已结束')).not.toBeInTheDocument();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '对应轮次已结束');

    rerender(<MessageView message={message({ author: 'user', delivery: 'queued', delivery_applicable: true })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(screen.queryByText('已保存 · 待投递')).not.toBeInTheDocument();
    expect(screen.getByRole('article', { name: '你的消息' })).toHaveAttribute('data-delivery-status', '已保存 · 待投递');
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '已保存 · 待投递');

    rerender(<MessageView message={message({ author: 'user', delivery: 'writing', delivery_applicable: true, task_id: 'task-1', run_id: 'run-1', recipient: 'codex-one' })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '正在投递 · 发往 分析实例');

    rerender(<MessageView message={message({ author: 'lab', kind: 'status', text: '执行者已开始运行', delivery: 'processed', delivery_applicable: true })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '对应轮次已结束');

    rerender(<MessageView message={message({ author: 'executor', kind: 'question', text: '等待主控回答', delivery: 'queued', delivery_applicable: true })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '已保存 · 待投递');

    // Abnormal delivery states remain visible with the `.delivery-alert` marker.
    rerender(<MessageView message={message({ author: 'user', delivery: 'failed', delivery_applicable: true })} instances={instances}/>);
    expect(screen.getByText('投递失败')).toBeVisible();
    expect(container.querySelector('.message-main header small.delivery-alert.is-danger')).not.toBeNull();

    rerender(<MessageView message={message({ author: 'lab', kind: 'status', text: '执行者已开始运行', delivery: 'reconcile', delivery_applicable: true })} instances={instances}/>);
    expect(screen.getByText('投递待核对')).toBeVisible();
    expect(container.querySelector('.message-main header small.delivery-alert')).not.toBeNull();

    // Retired non-RecordFact message stays visible so the user knows why it was not delivered.
    rerender(<MessageView message={message({
      author: 'user',
      delivery: 'queued',
      delivery_applicable: true,
      effective_pending: false,
      recipient: 'codex-one',
      target_run: 'run-1',
      retirement: { task_id: 'task-1', target_run: 'run-1', reason: 'run_ended', at_ms: null, time_source: null },
    })} instances={instances}/>);
    expect(screen.getByText('原运行已结束 · 未投递 · 目标 分析实例')).toBeVisible();
    expect(container.querySelector('.message-main header small.delivery-alert')).not.toBeNull();

    // Retired routine Lab RecordFact progress record stays quiet.
    rerender(<MessageView message={message({
      author: 'lab',
      kind: 'status',
      instance_id: 'codex-one',
      task_id: 'task-1',
      run_id: 'run-1',
      target_run: 'run-1',
      recipient: 'claude-one',
      delivery: 'queued',
      delivery_applicable: true,
      effective_pending: false,
      retirement: { task_id: 'task-1', target_run: 'run-1', reason: 'run_ended', at_ms: null, time_source: null },
      text: JSON.stringify({ RecordFact: { run_id: 'run-1', revision: 1, instance_id: 'codex-one', kind: { Exited: 'Succeeded' } } }),
      display_text: '原生进程已退出：成功',
    })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '原运行已结束 · 未投递 · 目标 审查实例');

    // Current-turn delivery alerts surface visibly; routine current-turn receipts stay quiet.
    const target = { session_id: 's1', attempt_id: 'a1', turn_id: 't1', instance_id: 'claude-one', native_session_id: 'ns1', native_turn_id: 'nt1', task_id: null, run_id: null };
    rerender(<MessageView message={message({
      author: 'user',
      delivery: 'queued',
      delivery_applicable: true,
      current_delivery: { target, state: 'rejected', write_id: 1, write_receipt: 'written', native_receipt: 'rejected', rejection_code: -32601, reason: null, created_at_ms: null, observed_at_ms: null, can_send_next: true },
    })} instances={instances}/>);
    expect(screen.getByText('当前轮拒绝 · 消息保留')).toBeVisible();
    expect(container.querySelector('.message-main header small.delivery-alert.is-danger')).not.toBeNull();

    rerender(<MessageView message={message({
      author: 'user',
      delivery: 'accepted',
      delivery_applicable: true,
      current_delivery: { target, state: 'accepted', write_id: 1, write_receipt: 'written', native_receipt: 'accepted', rejection_code: null, reason: null, created_at_ms: null, observed_at_ms: null, can_send_next: false },
    })} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '当前轮已确认接收');
  });
  it('shows a recorded executor submission without claiming its native turn has ended', () => {
    const { container } = render(<MessageView message={message({ author: 'executor', kind: 'submission', text: '{}', display_text: '已提交（修订 1）：检查完成，等待主控验收。', delivery: 'processed' })} instances={instances}/>);
    expect(screen.getByText('已提交（修订 1）：检查完成，等待主控验收。')).toBeVisible(); expect(screen.queryByText('对应轮次已结束')).not.toBeInTheDocument(); expect(container.querySelector('.message-main header small')).toBeNull();
  });
  it('does not apply a delivery label to an observed native diagnostic marker', () => {
    const { container, rerender } = render(<MessageView message={message({ author: 'lab', kind: 'status', text: 'native_stderr_output', delivery: 'processed' })} instances={instances}/>);
    expect(screen.getByText('原生运行时产生诊断输出')).toBeVisible(); expect(screen.queryByText('对应轮次已结束')).not.toBeInTheDocument(); expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).not.toHaveAttribute('title');
    rerender(<MessageView message={message({ author: 'lab', kind: 'status', text: 'native_stderr_output_detail', delivery: 'processed', delivery_applicable: true })} instances={instances}/>);
    expect(screen.getByText('native_stderr_output_detail')).toBeVisible(); expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '对应轮次已结束');
    rerender(<MessageView message={message({ author: 'lab', kind: 'status', text: 'native_stderr_output_detail', delivery: 'reconcile', delivery_applicable: true })} instances={instances}/>);
    expect(screen.getByText('投递待核对')).toBeVisible();
  });
  it('keeps native tool arguments, output, and errors on their own lines without interpreting Markdown', () => {
    const text = '工具失败：读取文件\n参数：{"path":"notes.md"}\n输出：[参考](https://example.com)\n错误：文件不存在';
    const { container } = render(<MessageView message={message({ author: 'executor', kind: 'tool', text, display_text: null })} instances={instances}/>);
    expect(container.querySelector('.message-content.plain-text > p')?.textContent).toBe(text); expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });
  it.each(['coordinator', 'executor'] as const)('keeps routine %s routed text delivery quiet and surfaces delivery alerts visibly', author => {
    const entry = message({ author, text: '同伴核查结果', delivery_applicable: true, recipient: 'codex-one', delivery: 'queued' });
    const { container, rerender } = render(<MessageView message={entry} instances={instances}/>);
    expect(container.querySelector('.message-main header small')).toBeNull();
    expect(container.querySelector('.message-content')).toHaveAttribute('title', '已保存 · 待投递 · 发往 分析实例');
    expect(container.querySelector('article')).toHaveAttribute('data-delivery-status', '已保存 · 待投递 · 发往 分析实例');
    rerender(<MessageView message={{ ...entry, delivery: 'reconcile' }} instances={instances}/>);
    expect(screen.getByText('投递待核对 · 发往 分析实例')).toBeVisible();
    expect(container.querySelector('.message-main header small.delivery-alert')).not.toBeNull();
  });
  it('uses role names rather than exposing unknown instance IDs in the conversation', () => {
    const { rerender } = render(<MessageView message={message({ instance_id: 'unknown-long-instance' })} instances={[]}/>); expect(screen.getByRole('article', { name: '主控的消息' })).toBeVisible(); expect(screen.queryByText('unknown-long-instance')).not.toBeInTheDocument();
    rerender(<MessageView message={message({ author: 'executor', instance_id: 'unknown-long-instance' })} instances={[]}/>); expect(screen.getByRole('article', { name: '执行者的消息' })).toBeVisible();
    rerender(<MessageView message={message({ author: 'user', instance_id: null })} instances={[]}/>); expect(screen.getByRole('article', { name: '你的消息' })).toBeVisible();
  });
  it('labels an observed native diagnostic without inventing its contents or rewriting ordinary chat', () => {
    const { rerender } = render(<MessageView message={message({ author: 'lab', kind: 'status', text: 'native_stderr_output' })} instances={instances}/>); expect(screen.getByText('原生运行时产生诊断输出')).toBeVisible();
    rerender(<MessageView message={message({ kind: 'text', text: 'native_stderr_output' })} instances={instances}/>); expect(screen.getByText('native_stderr_output')).toBeVisible();
  });

  it('renders model and coordinator switch status records through ModelSwitchDivider instead of a Lab event bubble', () => {
    const { container, rerender } = render(
      <MessageView
        message={message({ id: 'evt-1-model-switch', author: 'lab', kind: 'status', text: '已将模型从 sonnet 切换为 opus' })}
        instances={instances}
      />,
    );
    expect(container.querySelector('.model-switch-divider')).toHaveAttribute('data-switch-kind', 'model');
    expect(container.querySelector('.chat-event')).toBeNull();
    expect(screen.getByText('已将模型从 sonnet 切换为 opus')).toBeVisible();

    rerender(
      <MessageView
        message={message({ id: 'evt-2-coordinator-switch', author: 'lab', kind: 'status', instance_id: 'codex-one', text: '已将主控切换为 分析实例' })}
        instances={instances}
      />,
    );
    expect(container.querySelector('.model-switch-divider')).toHaveAttribute('data-switch-kind', 'coordinator');
    expect(container.querySelector('.model-switch-avatar')).toHaveAttribute('data-runtime', 'codex');
    expect(container.querySelector('.chat-event')).toBeNull();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders clickable PDF evidence chips with bbox tag, stale-version badge and verified inline [cite:N] chips', () => {
    const open = vi.fn();
    const bboxRef: MaterialEvidenceRef = {
      owner: { project_id: 'p', conversation_id: 'one' },
      material: { material_id: 'paper-1', version: '1' },
      content_digest: 'a'.repeat(64),
      integrity_origin: 'captured_file',
      location: {
        kind: 'pdf_page_text',
        page: 4,
        extractor_id: 'pdf-extract@0.12.1+lopdf@0.42.0',
        configuration_id: 'prismlab-pdf-v1-strict',
        text_digest: 'b'.repeat(64),
        start_byte: '0',
        end_byte: '0',
        bbox: { x: 0.1, y: 0.2, width: 0.5, height: 0.3 },
      },
    };
    const { container } = render(
      <EvidenceContext.Provider
        value={{
          owner: { project_id: 'p', conversation_id: 'one' },
          locked: false,
          add: vi.fn(() => true),
          open,
          materialMeta: { 'paper-1': { title: '消融论文', latestVersion: '3' } },
        }}
      >
        <MessageView
          message={message({
            author: 'user',
            text: '请核对图 2 结果 [cite:1]，未匹配标记 [cite:9] 保持原文。',
            evidence_refs: [bboxRef],
          })}
          instances={instances}
        />
      </EvidenceContext.Provider>,
    );

    // Unmatched inline marker stays plain text; verified [cite:1] becomes a clickable inline chip.
    expect(screen.getByText(/未匹配标记 \[cite:9\] 保持原文/)).toBeVisible();
    const inlineButton = container.querySelector('button.inline-evidence-cite') as HTMLButtonElement;
    expect(inlineButton).not.toBeNull();
    expect(inlineButton).toHaveTextContent('消融论文');
    expect(inlineButton).toHaveTextContent('p.4');
    expect(inlineButton).toHaveTextContent('图表选区');
    expect(inlineButton).toHaveTextContent('基于旧版');
    fireEvent.click(inlineButton);
    expect(open).toHaveBeenCalledWith(bboxRef);

    // MessageEvidence renders the full PdfEvidenceChip below the body as well.
    const evidenceRegion = screen.getByLabelText('消息引用的资料');
    expect(within(evidenceRegion).getByText('p.4')).toBeVisible();
    expect(within(evidenceRegion).getByText('图表选区')).toBeVisible();
    expect(within(evidenceRegion).getByText('基于旧版 v1')).toBeVisible();
    fireEvent.click(within(evidenceRegion).getByRole('button', { name: /^消融论文/u }));
    expect(open).toHaveBeenCalledTimes(2);
    expect(open).toHaveBeenLastCalledWith(bboxRef);
    expect(container.querySelector('[style]')).toBeNull();
  });
});
