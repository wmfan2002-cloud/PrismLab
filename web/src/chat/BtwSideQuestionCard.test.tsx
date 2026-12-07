import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import BtwSideQuestionCard, { isBareBtwCommand, parseBtwCommand, sideQuestionsToBtwExchanges } from './BtwSideQuestionCard';
import type { BtwExchange, BtwSideQuestionCardProps } from './BtwSideQuestionCard';
import type { SideQuestionExchangeView } from './types';

const askedAt = Date.UTC(2026, 10, 26, 6, 15, 42);

function exchange(overrides: Partial<BtwExchange> = {}): BtwExchange {
  return {
    id: 'btw-1',
    question: '这一步依赖哪些材料？',
    answer: '依赖上一轮的实验记录与冻结快照。',
    status: 'answered',
    askedAtMs: askedAt,
    ...overrides,
  };
}

function setup(overrides: Partial<BtwSideQuestionCardProps> = {}) {
  const onAsk = vi.fn();
  const onClose = vi.fn();
  const onClear = vi.fn();
  const props = { open: true, exchanges: [], onAsk, onClose, onClear, ...overrides };
  const view = render(<BtwSideQuestionCard {...props} />);
  return { onAsk, onClose, onClear, props, view };
}

const sourcePath = (name: string) => existsSync(resolve(process.cwd(), 'src/chat', name))
  ? resolve(process.cwd(), 'src/chat', name)
  : resolve(process.cwd(), 'web/src/chat', name);

describe('BtwSideQuestionCard', () => {
  it('renders nothing while closed and keeps Escape quiet', () => {
    const onClose = vi.fn();
    const { container } = render(
      <BtwSideQuestionCard open={false} exchanges={[]} onAsk={vi.fn()} onClose={onClose} />,
    );

    expect(container.firstChild).toBeNull();
    expect(screen.queryByRole('region', { name: '旁路提问' })).not.toBeInTheDocument();
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();
  });

  it('states the read-only contract and the non-interrupting busy note', () => {
    setup({ coordinatorBusy: true });

    expect(screen.getByRole('region', { name: '旁路提问' })).toBeVisible();
    expect(screen.getByText('旁路提问 (/btw)')).toBeVisible();
    expect(screen.getByText('只读 · 不调用工具 · 不写入主对话')).toBeVisible();
    expect(screen.getByRole('status')).toHaveTextContent('主控仍在后台推进，旁路提问不会打断当前轮次');
    expect(screen.getByText(/回答只显示在这里，不进入主对话记录/)).toBeVisible();

    const textarea = screen.getByRole('textbox', { name: '旁路提问内容' });
    expect(textarea.getAttribute('placeholder')).toContain('Enter 发送');
  });

  it('omits the busy note when the coordinator is idle', () => {
    setup();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('submits the trimmed question, clears the draft and keeps prior exchanges visible', async () => {
    const user = userEvent.setup();
    const { onAsk } = setup({ exchanges: [exchange(), exchange({ id: 'btw-0', status: 'error', error: '回答通道超时' })] });

    const textarea = screen.getByRole('textbox', { name: '旁路提问内容' });
    await user.type(textarea, '  这条结论的证据在哪？  ');
    await user.keyboard('{Enter}');

    await waitFor(() => expect(onAsk).toHaveBeenCalledWith('这条结论的证据在哪？'));
    expect(textarea).toHaveValue('');
    expect(screen.getByText('依赖上一轮的实验记录与冻结快照。')).toBeVisible();
    expect(screen.getByText('回答通道超时')).toBeVisible();
  });

  it('submits with the send button and keeps Shift+Enter for newlines', async () => {
    const user = userEvent.setup();
    const { onAsk } = setup();

    const textarea = screen.getByRole('textbox', { name: '旁路提问内容' });
    await user.type(textarea, '第一行');
    await user.keyboard('{Shift>}{Enter}{/Shift}');
    await user.type(textarea, '第二行');
    expect(onAsk).not.toHaveBeenCalled();
    expect(textarea).toHaveValue('第一行\n第二行');

    await user.click(screen.getByRole('button', { name: '发送' }));
    await waitFor(() => expect(onAsk).toHaveBeenCalledWith('第一行\n第二行'));
  });

  it('ignores empty drafts and Enter during IME composition', async () => {
    const user = userEvent.setup();
    const { onAsk } = setup();
    const textarea = screen.getByRole('textbox', { name: '旁路提问内容' });

    await user.type(textarea, '   ');
    await user.keyboard('{Enter}');
    expect(onAsk).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled();

    await user.type(textarea, '你好');
    fireEvent.keyDown(textarea, { key: 'Enter', keyCode: 229 });
    expect(onAsk).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: 'Enter', isComposing: true });
    expect(onAsk).not.toHaveBeenCalled();
    expect(textarea).toHaveValue('   你好');

    fireEvent.keyDown(textarea, { key: 'Enter' });
    await waitFor(() => expect(onAsk).toHaveBeenCalledWith('你好'));
  });

  it('closes on Escape and through the close button', async () => {
    const user = userEvent.setup();
    const { onClose } = setup();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: '关闭旁路提问' }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it('leaves Escape to an open modal, an IME composition and a handler that already consumed it', () => {
    const { onClose } = setup();

    const modal = document.createElement('div');
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    document.body.appendChild(modal);
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();
    modal.remove();

    const nativeModal = document.createElement('dialog');
    nativeModal.setAttribute('open', '');
    document.body.appendChild(nativeModal);
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();
    nativeModal.remove();

    fireEvent.keyDown(document, { key: 'Escape', isComposing: true });
    fireEvent.keyDown(document, { key: 'Escape', keyCode: 229 });
    expect(onClose).not.toHaveBeenCalled();

    const consumed = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
    consumed.preventDefault();
    document.dispatchEvent(consumed);
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('shows a finished empty answer instead of waiting forever', () => {
    setup({ exchanges: [exchange({ answer: '   ', status: 'answered' }), exchange({ id: 'btw-2', answer: null, status: 'answered' })] });

    expect(screen.getAllByText('（未返回正文）')).toHaveLength(2);
    expect(screen.queryByText('等待回答…')).not.toBeInTheDocument();
  });

  it('restores the draft when asking fails, and keeps anything typed since', async () => {
    const user = userEvent.setup();
    let fail!: (error: unknown) => void;
    const onAsk = vi.fn(() => new Promise<void>((_, reject) => { fail = reject; }));
    setup({ onAsk });
    const textarea = screen.getByRole('textbox', { name: '旁路提问内容' });

    await user.type(textarea, '证据在哪？');
    await user.keyboard('{Enter}');
    await waitFor(() => expect(textarea).toHaveValue(''));
    await act(async () => { fail(new Error('offline')); });
    await waitFor(() => expect(textarea).toHaveValue('证据在哪？'));

    await user.keyboard('{Enter}');
    await waitFor(() => expect(textarea).toHaveValue(''));
    await user.type(textarea, '我又补了一句');
    await act(async () => { fail(new Error('offline')); });
    expect(textarea).toHaveValue('我又补了一句');
  });

  it('isolates draft and ignores late in-flight rejections across conversation switches (key change)', async () => {
    const user = userEvent.setup();
    let rejectConvA!: (error: unknown) => void;
    const askConvA = vi.fn(() => new Promise<void>((_, reject) => { rejectConvA = reject; }));
    const askConvB = vi.fn();
    const { rerender } = render(
      <BtwSideQuestionCard
        key="project:conv-a"
        open
        exchanges={[]}
        onAsk={askConvA}
        onClose={vi.fn()}
      />,
    );

    const textareaA = screen.getByRole('textbox', { name: '旁路提问内容' });
    await user.type(textareaA, '会话 A 的旁路草稿');
    await user.keyboard('{Enter}');
    await waitFor(() => expect(askConvA).toHaveBeenCalledWith('会话 A 的旁路草稿'));

    // Switch conversation before Conv A's request settles.
    rerender(
      <BtwSideQuestionCard
        key="project:conv-b"
        open
        exchanges={[]}
        onAsk={askConvB}
        onClose={vi.fn()}
      />,
    );

    const textareaB = screen.getByRole('textbox', { name: '旁路提问内容' });
    expect(textareaB).toHaveValue('');
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled();

    // Late rejection from Conv A must never write Conv A's draft into Conv B.
    await act(async () => { rejectConvA(new Error('conv-a failed')); });
    await act(async () => { await Promise.resolve(); });
    expect(textareaB).toHaveValue('');
    expect(askConvB).not.toHaveBeenCalled();
  });

  it('offers clearing only when there is history and reports failures without a fake answer', async () => {
    const user = userEvent.setup();
    const { onClear } = setup({ exchanges: [exchange({ status: 'asking', answer: null })] });

    expect(screen.getByText('等待回答…')).toBeVisible();
    expect(screen.queryByText('依赖上一轮的实验记录与冻结快照。')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '清空' }));
    expect(onClear).toHaveBeenCalledTimes(1);
  });

  it('hides the clear action when there is no history or no clear handler', () => {
    const first = setup({ exchanges: [] });
    expect(screen.queryByRole('button', { name: '清空' })).not.toBeInTheDocument();
    first.view.unmount();

    const second = setup({ exchanges: [exchange()], onClear: undefined });
    expect(screen.queryByRole('button', { name: '清空' })).not.toBeInTheDocument();
    expect(second.onClear).not.toHaveBeenCalled();
  });
  it('disables asking without removing the read-only contract', () => {
    setup({ disabled: true });

    expect(screen.getByRole('textbox', { name: '旁路提问内容' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled();
    expect(screen.getByText('当前不可提问')).toBeVisible();
    expect(screen.getByText('只读 · 不调用工具 · 不写入主对话')).toBeVisible();
  });

  it('displays the specific disabledReason when asking is disabled', () => {
    const reason = '当前主控运行时为 Codex，暂不支持强制无工具的旁路提问。';
    setup({ disabled: true, disabledReason: reason });

    const textarea = screen.getByRole('textbox', { name: '旁路提问内容' });
    expect(textarea).toBeDisabled();
    expect(screen.getByRole('button', { name: '发送' })).toBeDisabled();
    expect(screen.getByText(reason)).toBeVisible();
    expect(screen.queryByText('当前不可提问')).not.toBeInTheDocument();
    expect(textarea).toHaveAccessibleDescription(reason);
  });

  it('keeps the strict CSP surface: no inline styles, no local stylesheet import', () => {
    const source = readFileSync(sourcePath('BtwSideQuestionCard.tsx'), 'utf8');
    const css = readFileSync(sourcePath('btw-side-question.css'), 'utf8');

    expect(source).not.toMatch(/\sstyle=/);
    expect(source).not.toMatch(/<style/);
    expect(source).not.toMatch(/CSSProperties/);
    expect(source).not.toMatch(/btw-side-question\.css/);
    expect(css).not.toMatch(/<style/);
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
  });

  it('renders cleanly without a timestamp span when askedAtMs is null or non-finite', () => {
    const { view } = setup({
      exchanges: [
        exchange({ id: 'btw-null', askedAtMs: null, question: '时钟不可用时的提问' }),
        exchange({ id: 'btw-nan', askedAtMs: Number.NaN, question: '异常时间戳的提问' }),
      ],
    });

    expect(screen.getByText('时钟不可用时的提问')).toBeVisible();
    expect(screen.getByText('异常时间戳的提问')).toBeVisible();
    expect(view.container.querySelector('.btw-side-question-time')).toBeNull();
    expect(view.container.textContent).not.toMatch(/NaN|Invalid Date/);
  });

  it('stops the pending pulse when the app asks for reduced motion', () => {
    const css = readFileSync(sourcePath('btw-side-question.css'), 'utf8');
    expect(css).toMatch(/:root\[data-reduced-motion='true'\] \.btw-side-question-pending::before \{[^}]*animation: none;[^}]*opacity: 0\.65;/);
  });
});

describe('sideQuestionsToBtwExchanges', () => {
  it('maps snake_case SideQuestionExchangeView records while preserving order', () => {
    const items: SideQuestionExchangeView[] = [
      {
        id: 'sq-1',
        command_id: 'btw-1',
        question: '当前跑到哪一步了？',
        answer: '正在汇总实验表格。',
        status: 'answered',
        error: null,
        asked_at_ms: 1700000001000,
        answered_at_ms: 1700000002500,
      },
      {
        id: 'sq-2',
        command_id: 'btw-2',
        question: '是否修改了核心配置？',
        answer: null,
        status: 'asking',
        error: null,
        asked_at_ms: 1700000003000,
        answered_at_ms: null,
      },
      {
        id: 'sq-3',
        command_id: 'btw-3',
        question: '上次为什么报错？',
        answer: null,
        status: 'error',
        error: '旁路通道暂时超时。',
        asked_at_ms: null,
        answered_at_ms: 1700000005000,
      },
    ];

    expect(sideQuestionsToBtwExchanges(items)).toEqual([
      {
        id: 'sq-1',
        question: '当前跑到哪一步了？',
        answer: '正在汇总实验表格。',
        status: 'answered',
        error: null,
        askedAtMs: 1700000001000,
      },
      {
        id: 'sq-2',
        question: '是否修改了核心配置？',
        answer: null,
        status: 'asking',
        error: null,
        askedAtMs: 1700000003000,
      },
      {
        id: 'sq-3',
        question: '上次为什么报错？',
        answer: null,
        status: 'error',
        error: '旁路通道暂时超时。',
        askedAtMs: null,
      },
    ]);
    expect(sideQuestionsToBtwExchanges(null)).toEqual([]);
    expect(sideQuestionsToBtwExchanges(undefined)).toEqual([]);
  });
});

describe('isBareBtwCommand', () => {
  it('matches only a bare /btw command regardless of case or surrounding whitespace', () => {
    expect(isBareBtwCommand('/btw')).toBe(true);
    expect(isBareBtwCommand('  /BTW  ')).toBe(true);
    expect(isBareBtwCommand('/btw 当前进度')).toBe(false);
    expect(isBareBtwCommand('/btwfoo')).toBe(false);
    expect(isBareBtwCommand('')).toBe(false);
  });
});

describe('parseBtwCommand', () => {
  it('extracts and trims the question after a case-insensitive /btw', () => {
    expect(parseBtwCommand('/btw 为什么这里要重试？')).toBe('为什么这里要重试？');
    expect(parseBtwCommand('  /BTW   Why retry here?  ')).toBe('Why retry here?');
    expect(parseBtwCommand('/Btw 多行\n也可以')).toBe('多行\n也可以');
  });

  it('returns null for plain text, a bare command and near misses', () => {
    expect(parseBtwCommand('为什么这里要重试？')).toBeNull();
    expect(parseBtwCommand('/btw')).toBeNull();
    expect(parseBtwCommand('   /btw   ')).toBeNull();
    expect(parseBtwCommand('/btwfoo 不是命令')).toBeNull();
    expect(parseBtwCommand('请用 /btw 解释')).toBeNull();
    expect(parseBtwCommand('')).toBeNull();
  });
});
