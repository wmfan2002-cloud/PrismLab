import { useState } from 'react';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import QuestionDialog, { type QuestionAttachmentDraft } from './QuestionDialog';
import { nativeQuestionStatus } from './nativeQuestion';
import type { NativeQuestion, QuestionRecord } from './types';
import type { CommandState } from './useCommand';

const options = ['1. 重试 — 同一任务新 Run', '2. 不重试 — 如实结束', '3. Type something.'];
const command: CommandState = { execute: vi.fn(), retry: vi.fn(), clear: vi.fn(), busy: false, error: null, uncertain: false, locked: false, conflict: false };
function record(native: NativeQuestion | null = { input: { kind: 'select', options }, response_delivery: 'pending', cancelled: false }): QuestionRecord {
  return { id: 'native-q', task_id: null, run_id: null, instance_id: 'main', revision: null, dependent_work: null, question: '是否重试同一任务？', answer: null, answered_by: null, answers: [], native, closed_reason: null };
}
function Subject({ question = record(), open = true, onSubmit = vi.fn(), onCancel = vi.fn(), onClose = vi.fn(), onRetry = vi.fn(), inline = false, focusRequest = 0, attachments, onAddAttachments, onRemoveAttachment }: {
  question?: QuestionRecord; open?: boolean; onSubmit?: (text: string) => void; onCancel?: () => void; onClose?: () => void; onRetry?: () => void;
  inline?: boolean; focusRequest?: number;
  attachments?: readonly QuestionAttachmentDraft[]; onAddAttachments?: (files: File[]) => void; onRemoveAttachment?: (id: string) => void;
}) {
  const [answer, setAnswer] = useState('');
  return <QuestionDialog question={question} record={question} open={open} answer={answer} onAnswer={setAnswer} instances={[]} command={command} connected inline={inline} focusRequest={focusRequest} attachments={attachments} onAddAttachments={onAddAttachments} onRemoveAttachment={onRemoveAttachment} onSubmit={() => onSubmit(answer)} onCancel={onCancel} onClose={onClose} onRetry={onRetry} onReview={async () => {}}/>;
}

describe('native user questions', () => {
  it.each([true, false])('shows an identical single prompt once while describing its answer group (inline=%s)', inline => {
    const text = '这次比较以哪项指标为主？';
    const question = { ...record({ input: { kind: 'form', questions: [{ id: 'metric', header: '主要指标', question: ` ${text} `, options: [{ label: '质量', description: '统一样本条件' }], allow_other: true }] }, response_delivery: 'pending', cancelled: false }), question: text };
    const submit = vi.fn(); render(<Subject question={question} inline={inline} onSubmit={submit}/>);
    expect(screen.getAllByText(text)).toHaveLength(1);
    expect(screen.getByRole('group', { name: '1 主要指标' })).toHaveAccessibleDescription(text);
    fireEvent.click(screen.getByRole('radio', { name: '其他答复' }));
    fireEvent.change(screen.getByRole('textbox', { name: '主要指标 · 其他答复' }), { target: { value: '保留原文与单位' } });
    fireEvent.click(screen.getByRole('button', { name: '提交答复' }));
    expect(submit).toHaveBeenCalledWith('{"metric":["保留原文与单位"]}');
  });
  it('keeps a different form prompt and all paginated questions visible in their own context', () => {
    const native: NativeQuestion = { input: { kind: 'form', questions: [
      { id: 'metric', header: '指标', question: '先比较哪个指标？', options: null, allow_other: false },
      { id: 'scope', header: '范围', question: '使用哪份数据？', options: null, allow_other: false },
    ] }, response_delivery: 'pending', cancelled: false };
    render(<Subject inline question={{ ...record(native), question: '确认比较条件' }}/>);
    expect(screen.getByText('确认比较条件')).toBeVisible(); expect(screen.getByText('先比较哪个指标？')).toBeVisible();
    expect(screen.getByText('使用哪份数据？')).not.toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: '指标' }), { target: { value: '准确率' } });
    fireEvent.click(screen.getByRole('button', { name: '下一题' }));
    expect(screen.getByText('使用哪份数据？')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '上一题' }));
    expect(screen.getByRole('textbox', { name: '指标' })).toHaveValue('准确率');
  });
  it('retains the distinct prompt for a single form question', () => {
    render(<Subject inline question={{ ...record({ input: { kind: 'form', questions: [{ id: 'metric', header: '指标', question: '先比较哪个指标？', options: null, allow_other: false }] }, response_delivery: 'pending', cancelled: false }), question: '确认比较条件' }}/>);
    expect(screen.getByText('确认比较条件')).toBeVisible(); expect(screen.getByText('先比较哪个指标？')).toBeVisible();
  });
  it('returns a previously scrolled short dock to the existing answer card on explicit re-entry', () => {
    const question = record({ input: { kind: 'input', placeholder: null }, response_delivery: 'pending', cancelled: false });
    const { container, rerender } = render(<div className="chat-dock"><Subject question={question} inline/></div>);
    const dock = container.querySelector<HTMLElement>('.chat-dock')!; const card = screen.getByRole('region', { name: '回答主控问题' }); const input = screen.getByLabelText('你的答复');
    Object.defineProperties(dock, { clientHeight: { value: 320 }, scrollHeight: { value: 600 } }); dock.scrollTop = 200;
    vi.spyOn(dock, 'getBoundingClientRect').mockReturnValue({ top: 180 } as DOMRect); vi.spyOn(card, 'getBoundingClientRect').mockReturnValue({ top: -20 } as DOMRect);
    fireEvent.change(input, { target: { value: '保留当前答复' } }); rerender(<div className="chat-dock"><Subject question={question} inline focusRequest={1}/></div>);
    expect(dock.scrollTop).toBe(0); expect(input).toHaveFocus(); expect(input).toHaveValue('保留当前答复'); expect(screen.getByRole('region', { name: '回答主控问题' })).toBe(card);
  });
  it.each([true, false])('keeps question input open during IME composition (inline=%s)', inline => {
    const close = vi.fn(); const submit = vi.fn();
    render(<Subject inline={inline} question={record({ input: { kind: 'input', placeholder: null }, response_delivery: 'pending', cancelled: false })} onClose={close} onSubmit={submit}/>);
    const input = screen.getByLabelText('你的答复');
    fireEvent.compositionStart(input);
    fireEvent.change(input, { target: { value: '尚在选字' } });
    fireEvent.keyDown(input, { key: 'Escape', isComposing: false });
    fireEvent.submit(input.closest('form')!);
    expect(close).not.toHaveBeenCalled(); expect(submit).not.toHaveBeenCalled();
    fireEvent.compositionEnd(input);
    fireEvent.keyDown(input, { key: 'Escape', isComposing: true });
    fireEvent.keyDown(input, { key: 'Escape', keyCode: 229 });
    expect(close).not.toHaveBeenCalled(); expect(input).toHaveValue('尚在选字');
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(close).toHaveBeenCalledOnce();
  });
  it('has no automatic or recommended default and submits the exact offered value', () => {
    const submit = vi.fn(); render(<Subject onSubmit={submit}/>);
    expect(screen.getByRole('dialog', { name: '回答主控问题' })).toBeVisible();
    expect(screen.getAllByRole('radio')).toHaveLength(3);
    expect(screen.getAllByRole('radio').every(item => !(item as HTMLInputElement).checked)).toBe(true);
    expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
    fireEvent.click(screen.getByLabelText(options[1]));
    expect(submit).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '提交答复' }));
    expect(submit).toHaveBeenCalledWith(options[1]);
  });
  it('keeps free text verbatim and permits the native empty multi-select answer', () => {
    const submit = vi.fn(); render(<Subject question={record({ input: { kind: 'input', placeholder: '1,3' }, response_delivery: 'pending', cancelled: false })} onSubmit={submit}/>);
    expect(screen.getByPlaceholderText('1,3')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '提交答复' })); expect(submit).toHaveBeenLastCalledWith('');
    fireEvent.change(screen.getByLabelText('你的答复'), { target: { value: '  1,3\n我的说明  ' } });
    fireEvent.click(screen.getByRole('button', { name: '提交答复' })); expect(submit).toHaveBeenLastCalledWith('  1,3\n我的说明  ');
  });
  it('only cancels when the user explicitly chooses not to answer', () => {
    const cancel = vi.fn(); const close = vi.fn(); render(<Subject onCancel={cancel} onClose={close}/>);
    fireEvent.click(screen.getByRole('button', { name: '关闭对话框' })); expect(close).toHaveBeenCalledOnce(); expect(cancel).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '不回答并继续' })); expect(cancel).toHaveBeenCalledOnce();
  });
  it('disables a stopped question without silently changing the selection', () => {
    const question = record(); const { rerender } = render(<Subject question={question}/>);
    fireEvent.click(screen.getByLabelText(options[0]));
    rerender(<Subject question={{ ...question, closed_reason: '用户已停止本轮。' }} open={false}/>);
    expect(screen.getByLabelText(options[0])).toBeChecked(); expect(screen.getByLabelText(options[0])).toBeDisabled();
    expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
    expect(screen.queryByRole('button', { name: '不回答并继续' })).not.toBeInTheDocument();
    expect(screen.getByText('用户已停止本轮。')).toBeVisible();
  });
  it('shows saved and unqueued answers without claiming the native tool processed them', () => {
    const base = record(); const question = { ...base, answer: options[0], native: { ...base.native!, response_delivery: 'saved' as const } };
    const retry = vi.fn(); const { rerender } = render(<Subject question={question} open={false} onRetry={retry}/>);
    expect(screen.getByText(/答复已保存，尚未投递/)).toBeVisible();
    rerender(<Subject question={{ ...question, native: { ...question.native, response_delivery: 'not_queued' } }} open={false} onRetry={retry}/>);
    fireEvent.click(screen.getByRole('button', { name: '重试原答复' })); expect(retry).toHaveBeenCalledOnce();
    for (const state of ['queued', 'written', 'reconcile', 'resolved'] as const) {
      expect(nativeQuestionStatus({ native: { ...question.native, response_delivery: state } })).toBeTruthy();
    }
    expect(nativeQuestionStatus({})).toBeUndefined();
  });
  it('preserves the original executor free-text question contract', () => {
    render(<Subject question={{ ...record(null), task_id: 'task' }}/>);
    expect(screen.getByRole('dialog', { name: '回答执行者问题' })).toBeVisible();
    expect(screen.getByLabelText('你的答复')).toBeRequired(); expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
    expect(screen.getByText(/主控迟到的答复不会覆盖/)).toBeVisible();
    expect(screen.queryByRole('button', { name: '不回答并继续' })).not.toBeInTheDocument();
  });
  it('opens saved history for reading without an empty disabled form or a false draft warning', () => {
    const close = vi.fn(); render(<Subject question={{ ...record(null), answer: '采用指定版本的数据。' }} open={false} onClose={close}/>);
    expect(screen.getByRole('dialog', { name: '问题与答复' })).toBeVisible(); expect(screen.getByText('采用指定版本的数据。')).toBeVisible();
    expect(screen.queryByLabelText('你的答复')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '提交答复' })).not.toBeInTheDocument();
    expect(screen.queryByText(/你的输入仍保留/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '关闭' })); expect(close).toHaveBeenCalledOnce();
  });
  it('shows structured history and explicit cancellation without hiding a late answer', () => {
    const native: NativeQuestion = { input: { kind: 'form', questions: [{ id: 'q', header: '方法', question: '比较方法？', options: null, allow_other: false }] }, response_delivery: 'resolved', cancelled: true };
    render(<Subject open={false} question={{ ...record(native), answer: '', answers: [
      { command_id: 'cancel', text: '', effective: true, answered_by: 'user', answered_at_ms: 1 },
      { command_id: 'late', text: '{"q":["固定样本"]}', effective: false, answered_by: 'main', answered_at_ms: 2 },
    ] }}/>);
    expect(screen.getByText('已选择不回答并继续。')).toBeVisible();
    expect(screen.getByText('方法：固定样本')).toBeVisible();
  });
  it('explains oversized utf8 and control characters instead of leaving a filled form silently disabled', () => {
    render(<Subject question={record({ input: { kind: 'form', questions: [{ id: 'q', header: '说明', question: '需要说明什么？', options: null, allow_other: false }] }, response_delivery: 'pending', cancelled: false })}/>);
    fireEvent.change(screen.getByRole('textbox', { name: '说明' }), { target: { value: '中'.repeat(6000) } });
    expect(screen.getByRole('alert')).toHaveTextContent('答复超过 16 KiB');
    expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
    fireEvent.change(screen.getByRole('textbox', { name: '说明' }), { target: { value: 'a\u0085b' } });
    expect(screen.getByRole('alert')).toHaveTextContent('“说明”含有不可提交的控制字符');
    fireEvent.change(screen.getByRole('textbox', { name: '说明' }), { target: { value: '普通文字\n允许换行\t和制表符' } });
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '提交答复' })).toBeEnabled();
  });
});

describe('question answer attachments', () => {
  const openTextQuestion = () => record({ input: { kind: 'input', placeholder: null }, response_delivery: 'pending', cancelled: false });
  const plainTextQuestion = (): QuestionRecord => ({ ...record(null), task_id: null });
  const shot = (name: string, type = 'image/png') => new File(['png'], name, { type });
  const attachment = (overrides: Partial<QuestionAttachmentDraft> = {}): QuestionAttachmentDraft => ({ id: 'a1', name: '截图.png', mimeType: 'image/png', sizeBytes: 2048, status: 'ready', ...overrides });
  function pasteInto(target: HTMLElement, files: File[]) {
    const event = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(event, 'clipboardData', { value: { files, getData: () => '' } });
    target.dispatchEvent(event);
    return event;
  }

  it('adds picked files and pasted screenshots on an open-text question', () => {
    const add = vi.fn();
    render(<Subject question={openTextQuestion()} onAddAttachments={add}/>);
    const dialog = screen.getByRole('dialog');
    expect(screen.getByRole('button', { name: '添加文件或截图' })).toBeVisible();
    const picker = dialog.querySelector<HTMLInputElement>('input[type="file"]')!;
    expect(picker).toHaveAttribute('multiple');
    const picked = shot('图表.png');
    Object.defineProperty(picker, 'files', { configurable: true, value: [picked] });
    fireEvent.change(picker);
    expect(add).toHaveBeenCalledWith([picked]);

    const pasted = shot('粘贴截图.png');
    const imageEvent = pasteInto(screen.getByLabelText('你的答复'), [pasted]);
    expect(add).toHaveBeenLastCalledWith([pasted]);
    expect(imageEvent.defaultPrevented).toBe(true);

    add.mockClear();
    const notesEvent = pasteInto(screen.getByLabelText('你的答复'), [new File(['notes'], 'notes.txt', { type: 'text/plain' })]);
    expect(add).not.toHaveBeenCalled();
    expect(notesEvent.defaultPrevented).toBe(false);
  });

  it('keeps choice-based questions free of attachment controls even when a handler is supplied', () => {
    const structured: QuestionRecord = { ...record(null), options: [{ label: '质量优先' }, { label: '速度优先' }] };
    const nativeSelect = record();
    const nativeForm = record({ input: { kind: 'form', questions: [{ id: 'q', header: '方法', question: '比较方法？', options: null, allow_other: false }] }, response_delivery: 'pending', cancelled: false });
    for (const question of [structured, nativeSelect, nativeForm]) {
      const { unmount } = render(<Subject question={question} onAddAttachments={vi.fn()} onRemoveAttachment={vi.fn()} attachments={[attachment()]}/>);
      const dialog = screen.getByRole('dialog');
      expect(screen.queryByRole('button', { name: '添加文件或截图' })).not.toBeInTheDocument();
      expect(dialog.querySelector('input[type="file"]')).toBeNull();
      expect(dialog.innerHTML).not.toContain('question-attachment');
      unmount();
    }
  });

  it.each(['uploading', 'error'] as const)('blocks the submit while an attachment is %s', status => {
    const submit = vi.fn();
    render(<Subject question={plainTextQuestion()} onSubmit={submit} attachments={[attachment({ status })]} onAddAttachments={vi.fn()} onRemoveAttachment={vi.fn()}/>);
    const textarea = screen.getByLabelText('你的答复');
    fireEvent.change(textarea, { target: { value: '已写好答复' } });
    const button = screen.getByRole('button', { name: '提交答复' });
    expect(button).toBeDisabled();
    fireEvent.click(button);
    fireEvent.submit(textarea.closest('form')!);
    expect(submit).not.toHaveBeenCalled();
    if (status === 'uploading') expect(screen.getByText('附件上传中，完成后可提交答复…')).toBeVisible();
    else expect(screen.getByText('有附件上传失败，请移除或重新添加后再提交。')).toBeVisible();
  });

  it('submits a ready attachment on its own and removes it on request', () => {
    const submit = vi.fn(); const remove = vi.fn();
    render(<Subject question={plainTextQuestion()} onSubmit={submit} attachments={[attachment()]} onAddAttachments={vi.fn()} onRemoveAttachment={remove}/>);
    expect(screen.getByText('截图.png')).toBeVisible();
    expect(screen.getByText('2 KB')).toBeVisible();
    const button = screen.getByRole('button', { name: '提交答复' });
    expect(button).toBeEnabled();
    fireEvent.click(button);
    expect(submit).toHaveBeenCalledWith('');
    fireEvent.click(screen.getByRole('button', { name: '移除附件 截图.png' }));
    expect(remove).toHaveBeenCalledWith('a1');
  });

  it('leaves open-text answers unchanged for callers that supply no upload handler', () => {
    render(<Subject question={plainTextQuestion()}/>);
    expect(screen.queryByRole('button', { name: '添加文件或截图' })).not.toBeInTheDocument();
    expect(screen.getByLabelText('你的答复')).toBeRequired();
  });

  it('keeps rich-text clipboard text instead of hijacking it as an image', () => {
    const add = vi.fn();
    render(<Subject question={plainTextQuestion()} onAddAttachments={add} onRemoveAttachment={vi.fn()}/>);
    const event = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(event, 'clipboardData', {
      value: { files: [shot('来自表格的预览.png')], getData: (type: string) => (type === 'text/plain' ? '  指标\t数值\n准确率\t0.78  ' : '') },
    });
    screen.getByLabelText('你的答复').dispatchEvent(event);
    expect(add).not.toHaveBeenCalled();
    expect(event.defaultPrevented).toBe(false);
  });

  it('keeps an attachment-only draft visible after the question stops waiting', () => {
    render(<Subject question={plainTextQuestion()} open={false} attachments={[attachment()]} onAddAttachments={vi.fn()} onRemoveAttachment={vi.fn()}/>);
    expect(screen.getByText('此问题已不再等待答复。你的输入仍保留。')).toBeVisible();
    expect(screen.getByText('截图.png')).toBeVisible();
    expect(screen.getByRole('button', { name: '移除附件 截图.png' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled();
  });

  it('moves focus to the next chip, then the add button, after a keyboard removal', async () => {
    const remove = vi.fn();
    render(<Subject question={plainTextQuestion()} attachments={[attachment(), attachment({ id: 'a2', name: '图表.png' })]} onAddAttachments={vi.fn()} onRemoveAttachment={remove}/>);
    const first = screen.getByRole('button', { name: '移除附件 截图.png' });
    const second = screen.getByRole('button', { name: '移除附件 图表.png' });

    first.focus();
    fireEvent.click(first, { detail: 0 });
    expect(remove).toHaveBeenLastCalledWith('a1');
    await waitFor(() => expect(second).toHaveFocus());

    fireEvent.click(second, { detail: 0 });
    expect(remove).toHaveBeenLastCalledWith('a2');
    await waitFor(() => expect(screen.getByRole('button', { name: '添加文件或截图' })).toHaveFocus());
  });

  it('keeps pointer removal from stealing focus and enlarges the chip target on touch', () => {
    const remove = vi.fn();
    render(<Subject question={plainTextQuestion()} attachments={[attachment(), attachment({ id: 'a2', name: '图表.png' })]} onAddAttachments={vi.fn()} onRemoveAttachment={remove}/>);
    const textarea = screen.getByLabelText('你的答复');
    textarea.focus();
    fireEvent.click(screen.getByRole('button', { name: '移除附件 截图.png' }), { detail: 1 });
    expect(remove).toHaveBeenCalledWith('a1');
    expect(textarea).toHaveFocus();
    expect(screen.getByRole('dialog').querySelector('.question-attachment-remove')).toHaveClass('pointer-coarse:size-6');
  });

  it('renders every attachment state without inline styles', () => {
    render(<Subject question={plainTextQuestion()} onAddAttachments={vi.fn()} onRemoveAttachment={vi.fn()} attachments={[
      attachment(), attachment({ id: 'a2', name: '图表.png', status: 'uploading' }), attachment({ id: 'a3', name: '笔记.txt', mimeType: 'text/plain', sizeBytes: 512, status: 'error', error: '上传中断' }),
    ]}/>);
    const dialog = screen.getByRole('dialog');
    expect(dialog.querySelectorAll('[style]')).toHaveLength(0);
    expect(dialog.querySelectorAll('style')).toHaveLength(0);
    expect(dialog.innerHTML).not.toContain('style=');
    expect(screen.getByRole('button', { name: '移除附件 笔记.txt' })).toBeVisible();
  });
});
