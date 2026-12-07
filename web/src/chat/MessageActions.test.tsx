import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { instances } from '../test/chatFixtures';
import MessageActions from './MessageActions';
import ChatMessage from './ChatMessage';
import MessageView from './MessageView';
import AssistantText from './transcript/AssistantText';
import { TranscriptProvider } from './transcript/context';
import type { Message } from './types';

const TEST_DIR = dirname(fileURLToPath(import.meta.url));
const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
afterEach(() => { if (original) Object.defineProperty(navigator, 'clipboard', original); else Reflect.deleteProperty(navigator, 'clipboard'); vi.useRealTimers(); });
function clipboard(writeText = vi.fn().mockResolvedValue(undefined)) { Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } }); return writeText; }

function userMessage(overrides: Partial<Message> = {}): Message {
  return {
    id: 'user-msg-1',
    sequence: '1',
    author: 'user',
    instance_id: null,
    task_id: null,
    run_id: null,
    kind: 'text',
    text: '请总结本次消融实验',
    delivery: 'processed',
    delivery_applicable: true,
    recipient: null,
    turn_id: null,
    ...overrides,
  };
}

describe('message copy actions', () => {
  it('copies exact Markdown and whitespace and only confirms after the clipboard resolves', async () => {
    let resolve!: () => void; const write = clipboard(vi.fn(() => new Promise<void>(done => { resolve = done; })));
    const text = '  ## 标题\n```ts\nconst n = 1;\n```\n'; render(<MessageActions text={text}/>);
    fireEvent.click(screen.getByRole('button', { name: '复制消息' })); expect(write).toHaveBeenCalledWith(text);
    expect(screen.getByRole('button', { name: '复制消息' })).toBeDisabled(); expect(screen.queryByText('已复制')).not.toBeInTheDocument();
    await act(async () => resolve()); expect(screen.getByRole('status')).toHaveTextContent('已复制');
  });
  it('reports a clipboard rejection without pretending success and supports retry', async () => {
    const write = clipboard(vi.fn().mockRejectedValueOnce(new Error('permission denied')).mockResolvedValueOnce(undefined));
    render(<MessageActions text="保持文字可选" label="复制答复"/>); fireEvent.click(screen.getByRole('button', { name: '复制答复' }));
    await screen.findByText('复制未完成，请选中文字复制。'); expect(screen.queryByText('permission denied')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '复制答复' })); await screen.findByText('已复制'); expect(write).toHaveBeenCalledTimes(2);
  });
  it('handles unavailable clipboard, empty content, and clears confirmation on new text', async () => {
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: undefined });
    const { rerender } = render(<MessageActions text="文本"/>); fireEvent.click(screen.getByRole('button', { name: '复制消息' }));
    await screen.findByText('复制未完成，请选中文字复制。');
    clipboard(); rerender(<MessageActions text="新文本"/>); expect(screen.getByRole('status')).toBeEmptyDOMElement();
    fireEvent.click(screen.getByRole('button', { name: '复制消息' })); await screen.findByText('已复制');
    rerender(<MessageActions text=""/>); expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });
  it('does not attach a late clipboard confirmation to a newer message', async () => {
    let resolve!: () => void; clipboard(vi.fn(() => new Promise<void>(done => { resolve = done; })));
    const { rerender } = render(<MessageActions text="旧消息"/>); fireEvent.click(screen.getByRole('button', { name: '复制消息' }));
    rerender(<MessageActions text="新消息"/>); await act(async () => resolve()); expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });
  it('uses the real copy action in user messages and native prose, with no action on streaming text', async () => {
    const write = clipboard(); const text = '**保留 Markdown 源文**';
    const { unmount } = render(<ChatMessage author="你" role="user" content={text}/>); fireEvent.click(screen.getByRole('button', { name: '复制消息' }));
    await waitFor(() => expect(write).toHaveBeenCalledWith(text)); unmount();
    const { rerender } = render(<AssistantText text={text} streaming/>); expect(screen.queryByRole('button')).not.toBeInTheDocument();
    rerender(<AssistantText text={text}/>); fireEvent.click(screen.getByRole('button', { name: '复制消息' })); await waitFor(() => expect(write).toHaveBeenCalledTimes(2));
  });
  it('expires a successful confirmation without repeating the copy', async () => {
    vi.useFakeTimers(); const write = clipboard(); render(<MessageActions text="结果"/>);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '复制消息' })); });
    expect(screen.getByText('已复制')).toBeVisible(); act(() => vi.advanceTimersByTime(2000));
    expect(screen.getByRole('status')).toBeEmptyDOMElement(); expect(write).toHaveBeenCalledOnce();
  });
  it('renders a fork action button when onFork is supplied and respects forkDisabled', () => {
    const onFork = vi.fn();
    const { rerender } = render(<MessageActions text="讨论要点" onFork={onFork}/>);
    const button = screen.getByRole('button', { name: '分叉新对话' });
    expect(button).toBeEnabled();
    fireEvent.click(button);
    expect(onFork).toHaveBeenCalledOnce();
    rerender(<MessageActions text="讨论要点" onFork={onFork} forkDisabled/>);
    expect(screen.getByRole('button', { name: '分叉新对话' })).toBeDisabled();
  });
  it('uses compact 13px icons and clean asymmetric action sets for user messages vs assistant outputs', () => {
    const onQuote = vi.fn();
    const onReuse = vi.fn();
    const onToggleBookmark = vi.fn();
    const onForkMessage = vi.fn();

    const userView = render(
      <TranscriptProvider
        instances={instances}
        onQuote={onQuote}
        onReuse={onReuse}
        isBookmarked={() => false}
        onToggleBookmark={onToggleBookmark}
        onForkMessage={onForkMessage}
      >
        <MessageView message={userMessage()} instances={instances}/>
      </TranscriptProvider>,
    );
    expect(userView.container.querySelectorAll('.message-actions button').length).toBe(3);
    expect([...userView.container.querySelectorAll('.message-actions button')].map(button => button.getAttribute('aria-label'))).toEqual([
      '复制消息',
      '复用文字',
      '引用',
    ]);
    expect(screen.queryByRole('button', { name: '收藏此消息' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '分叉新对话' })).not.toBeInTheDocument();
    for (const svg of userView.container.querySelectorAll('.message-actions svg')) {
      expect(svg).toHaveAttribute('width', '13');
      expect(svg).toHaveAttribute('height', '13');
    }
    userView.unmount();

    const assistantView = render(
      <TranscriptProvider
        instances={instances}
        onQuote={onQuote}
        onReuse={onReuse}
        isBookmarked={() => false}
        onToggleBookmark={onToggleBookmark}
        onForkMessage={onForkMessage}
      >
        <AssistantText text="实验结果显示准确率提升 2.4%。" messageId="assistant-msg-1"/>
      </TranscriptProvider>,
    );
    expect([...assistantView.container.querySelectorAll('.message-actions button')].map(button => button.getAttribute('aria-label'))).toEqual([
      '复制消息',
      '引用',
      '收藏此消息',
    ]);
    expect(screen.queryByRole('button', { name: '复用文字' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '分叉新对话' })).not.toBeInTheDocument();
    for (const svg of assistantView.container.querySelectorAll('.message-actions svg')) {
      expect(svg).toHaveAttribute('width', '13');
      expect(svg).toHaveAttribute('height', '13');
    }
  });
  it('enforces hover-only message actions (including latest turn) and team sidebar scroll containment CSS contracts', () => {
    const actionsCss = readFileSync(resolve(TEST_DIR, 'message-actions.css'), 'utf8');
    expect(actionsCss).toContain('.turn-unified-footer > .message-actions:where(:not(.has-error))');
    expect(actionsCss).toContain('width: 24px; height: 24px;');
    expect(actionsCss).toContain('width: 13px; height: 13px;');
    expect(actionsCss).toContain('margin-left: -5px;');
    expect(actionsCss).toContain('margin-inline-end: -5px;');
    expect(actionsCss).not.toMatch(/\.transcript-turn:is\(:last-of-type,\s*\.is-latest-completed\)\s+\.turn-unified-footer\s*>\s*\.message-actions/);

    const chatCss = readFileSync(resolve(TEST_DIR, 'chat.css'), 'utf8');
    expect(chatCss).toContain('.chat-app-shell.workspace-shell > .main-shell > main:has(> .preserved-chat:not([hidden]))');
    expect(chatCss).toContain('grid-template-rows: minmax(0, 1fr);');
    expect(chatCss).toContain('overscroll-behavior: none;');
    expect(chatCss).toContain("[data-active-view='team']");

    const contextCss = readFileSync(resolve(TEST_DIR, 'chat-context.css'), 'utf8');
    expect(contextCss).toMatch(/\.collaboration-team-surface\s*\{[^}]*height:\s*100%[^}]*min-height:\s*0[^}]*overflow-y:\s*auto[^}]*overscroll-behavior:\s*contain/);

    const panesCss = readFileSync(resolve(TEST_DIR, '../panes/panes.css'), 'utf8');
    expect(panesCss).toMatch(/\.chat-workbench-shell\s*\{[^}]*height:\s*100%[^}]*min-height:\s*0[^}]*overflow:\s*hidden/);
  });
});
