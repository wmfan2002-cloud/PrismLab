import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ConversationViewport, useHistoryAnchor } from './ChatLayout';
import chatStyles from './chat.css?raw';

const observers: { notify: () => void; disconnect: ReturnType<typeof vi.fn> }[] = [];
beforeEach(() => {
  observers.length = 0;
  vi.stubGlobal('ResizeObserver', class {
    observe = vi.fn(); disconnect = vi.fn();
    constructor(notify: () => void) { observers.push({ notify, disconnect: this.disconnect }); }
  });
});

function HistoryReader({ cursor = '20', loading = false, scope = 'run-one', visible = true }: { cursor?: string | null; loading?: boolean; scope?: string; visible?: boolean }) {
  const ref = useRef<HTMLDivElement>(null); const mark = useHistoryAnchor(ref, cursor, loading, { scope, visible });
  return <div ref={ref} tabIndex={0} aria-label="历史阅读区">{cursor && <div className="history-earlier"><button onClick={mark}>更早</button></div>}<p data-transcript-anchor="message:kept">保留的记录</p><button>其他操作</button></div>;
}
function historyGeometry() {
  const viewport = screen.getByLabelText('历史阅读区'); const record = screen.getByText('保留的记录');
  const size = { height: 1000, top: 40, recordTop: 160 };
  Object.defineProperties(viewport, { scrollHeight: { get: () => size.height }, scrollTop: { get: () => size.top, set: (top: number) => { size.top = top; } } });
  vi.spyOn(viewport, 'getBoundingClientRect').mockImplementation(() => ({ top: 0, bottom: 300 } as DOMRect));
  vi.spyOn(record, 'getBoundingClientRect').mockImplementation(() => ({ top: size.recordTop - size.top, bottom: size.recordTop - size.top + 80 } as DOMRect));
  return { viewport, size };
}

describe('history reading anchor', () => {
  it('keeps the visible record when older history and live content arrive together', () => {
    const { rerender } = render(<HistoryReader/>); const { size } = historyGeometry();
    fireEvent.click(screen.getByRole('button', { name: '更早' })); rerender(<HistoryReader loading/>);
    size.height += 600; size.recordTop += 400; rerender(<HistoryReader cursor="10"/>);
    expect(size.top).toBe(440);
  });
  it('honors where the reader moved while the earlier page was loading', () => {
    const { rerender } = render(<HistoryReader/>); const { viewport, size } = historyGeometry();
    fireEvent.click(screen.getByRole('button', { name: '更早' })); rerender(<HistoryReader loading/>);
    size.top = 100; fireEvent.scroll(viewport);
    size.height += 600; size.recordTop += 400; rerender(<HistoryReader cursor="10"/>); expect(size.top).toBe(500);
  });
  it('does not apply an old history position to another run or tab', () => {
    const { rerender } = render(<HistoryReader/>); const { size } = historyGeometry();
    fireEvent.click(screen.getByRole('button', { name: '更早' })); rerender(<HistoryReader loading/>);
    size.top = 0; size.height = 1400; rerender(<HistoryReader scope="run-two"/>); expect(size.top).toBe(0);
  });
  it('restores only when visible and moves focus off a removed final-page button', () => {
    const { rerender } = render(<HistoryReader/>); const { viewport, size } = historyGeometry();
    const button = screen.getByRole('button', { name: '更早' }); button.focus(); fireEvent.click(button);
    rerender(<HistoryReader loading/>); size.height += 400; size.recordTop += 400;
    rerender(<HistoryReader cursor={null} visible={false}/>); expect(size.top).toBe(40);
    rerender(<HistoryReader cursor={null}/>); expect(size.top).toBe(440); expect(viewport).toHaveFocus();
  });
});
afterEach(() => { vi.unstubAllGlobals(); });
function resize() { act(() => { observers.forEach(observer => observer.notify()); }); }
function measure() {
  const viewport = screen.getByLabelText('主对话消息');
  const size = { height: 1000, client: 300, top: 700 };
  Object.defineProperties(viewport, {
    scrollHeight: { configurable: true, get: () => size.height },
    clientHeight: { configurable: true, get: () => size.client },
    scrollTop: { configurable: true, get: () => size.top, set: (top: number) => { size.top = Math.max(0, Math.min(top, size.height - size.client)); } },
  });
  fireEvent.scroll(viewport);
  return { viewport, size };
}

describe('conversation reading controls', () => {
  it('focuses directory search on opening and returns to its trigger when Escape closes a result', async () => {
    render(<ConversationViewport changeKey="directory" searchable={[{ key: 'message:one', label: '实验结果', text: '复核实验结果' }]}><p data-transcript-anchor="message:one">复核实验结果</p></ConversationViewport>);
    const trigger = screen.getByRole('button', { name: '搜索对话' }); trigger.focus(); fireEvent.click(trigger);
    const search = screen.getByRole('searchbox', { name: '搜索对话消息' }); expect(search).toHaveFocus();
    fireEvent.change(search, { target: { value: '实验' } }); fireEvent.keyDown(search, { key: 'ArrowDown' });
    await waitFor(() => expect(document.activeElement?.textContent).toContain('复核实验结果'));
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(screen.queryByRole('navigation', { name: '对话目录' })).not.toBeInTheDocument(); expect(trigger).toHaveFocus();
    fireEvent.click(trigger); expect(screen.getByRole('searchbox')).toHaveValue('实验'); expect(screen.getByRole('searchbox')).toHaveFocus();
  });
  it('keeps directory composition keys inside the input and closes only after composition ends', () => {
    render(<ConversationViewport changeKey="directory-ime" searchable={[{ key: 'message:one', label: '实验' }]}><p data-transcript-anchor="message:one">实验</p></ConversationViewport>);
    const trigger = screen.getByRole('button', { name: '搜索对话' }); trigger.focus(); fireEvent.click(trigger);
    const search = screen.getByRole('searchbox'); fireEvent.compositionStart(search);
    fireEvent.change(search, { target: { value: '实验' } }); fireEvent.keyDown(search, { key: 'Enter' }); fireEvent.keyDown(search, { key: 'Escape' });
    expect(screen.getByRole('navigation', { name: '对话目录' })).toBeVisible(); expect(search).toHaveFocus();
    fireEvent.compositionEnd(search); fireEvent.keyDown(search, { key: 'Escape' }); expect(trigger).toHaveFocus();
  });
  it('keeps the inspected tool, rather than an earlier visible message, stable when a group header appears', () => {
    const content = <><p data-transcript-anchor="earlier">更早记录</p><div data-transcript-anchor="activity:read"><button aria-expanded="true">已展开的读取</button><p>正在阅读的输出</p></div></>;
    const { rerender } = render(<ConversationViewport changeKey="1">{content}</ConversationViewport>);
    const { viewport, size } = measure(); let added = 0;
    vi.spyOn(viewport, 'getBoundingClientRect').mockImplementation(() => ({ top: 100, bottom: 400 } as DOMRect));
    vi.spyOn(screen.getByText('更早记录'), 'getBoundingClientRect').mockImplementation(() => ({ top: 810 - size.top, bottom: 900 - size.top } as DOMRect));
    vi.spyOn(screen.getByText('正在阅读的输出').parentElement!, 'getBoundingClientRect').mockImplementation(() => ({ top: 950 + added - size.top, bottom: 1050 + added - size.top } as DOMRect));
    fireEvent.click(screen.getByRole('button', { name: '已展开的读取' })); added = 30; size.height += 30;
    rerender(<ConversationViewport changeKey="2">{content}</ConversationViewport>);
    expect(size.top).toBe(730); expect(screen.getByText('正在阅读的输出').parentElement!.getBoundingClientRect().top).toBe(250);
  });
  it('places the return control outside the scrollable content instead of over a message', async () => {
    render(<ConversationViewport changeKey="1"><p>消息</p></ConversationViewport>);
    const { viewport, size } = measure(); fireEvent.wheel(viewport, { deltaY: -120 }); size.top = 100; fireEvent.scroll(viewport);
    const button = await screen.findByRole('button', { name: '查看最新消息' });
    expect(viewport).not.toContainElement(button);
    const style = document.createElement('style'); style.textContent = chatStyles; document.head.append(style);
    try { expect(getComputedStyle(button).position).not.toBe('absolute'); } finally { style.remove(); }
  });
  it('distinguishes a parked reading position from new activity, without counting history as news', async () => {
    const props = { changeKey: '1', earlier: { cursor: '10', loading: false, onLoad: vi.fn() } };
    const { rerender } = render(<ConversationViewport {...props}><p>当前消息</p></ConversationViewport>);
    const { viewport, size } = measure(); fireEvent.wheel(viewport, { deltaY: -120 }); size.top = 120; fireEvent.scroll(viewport);
    expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible(); expect(screen.queryByText('有新动态')).not.toBeInTheDocument();
    rerender(<ConversationViewport {...props} earlier={{ ...props.earlier, cursor: '5' }}><p>更早的消息</p><p>当前消息</p></ConversationViewport>);
    expect(screen.queryByText('有新动态')).not.toBeInTheDocument();
    size.height = 1300; rerender(<ConversationViewport {...props} changeKey="2"><p>当前消息</p><p>新到达的消息</p></ConversationViewport>);
    expect(size.top).toBe(120); expect(screen.getByText('有新动态')).toBeVisible();
    const jump = screen.getByRole('button', { name: '查看最新消息' }); jump.focus(); fireEvent.click(jump);
    expect(size.top).toBe(1000); expect(viewport).toHaveFocus(); expect(jump).not.toBeVisible();
    expect(screen.queryByText('有新动态')).not.toBeInTheDocument();
  });
  it('continues following through content and composer resizes, but never moves a parked reader', () => {
    const { unmount } = render(<ConversationViewport changeKey="1"><p>消息</p></ConversationViewport>);
    const { viewport, size } = measure(); size.client = 220; fireEvent.scroll(viewport); resize(); expect(size.top).toBe(780);
    size.height = 1400; resize(); expect(size.top).toBe(1180);
    fireEvent.wheel(viewport, { deltaY: -120 }); size.top = 320; fireEvent.scroll(viewport); size.height = 1700; size.client = 190; resize(); expect(size.top).toBe(320);
    unmount(); expect(observers.length).toBeGreaterThan(0); expect(observers.every(observer => observer.disconnect.mock.calls.length === 1)).toBe(true);
  });
  it('keeps follow intent while hidden and restores it only when the same conversation is shown', async () => {
    const { rerender } = render(<ConversationViewport changeKey="1"><p>消息</p></ConversationViewport>);
    const { viewport, size } = measure();
    rerender(<ConversationViewport changeKey="1" visible={false}><p>消息</p></ConversationViewport>);
    size.client = 0; size.height = 1600; resize(); expect(size.top).toBe(700);
    size.client = 300; rerender(<ConversationViewport changeKey="2"><p>新消息</p></ConversationViewport>); expect(size.top).toBe(1300);
    fireEvent.wheel(viewport, { deltaY: -120 }); size.top = 160; fireEvent.scroll(viewport);
    rerender(<ConversationViewport changeKey="2" visible={false}><p>新消息</p></ConversationViewport>);
    size.height = 1900; rerender(<ConversationViewport changeKey="3" visible={false}><p>新消息</p></ConversationViewport>);
    rerender(<ConversationViewport changeKey="3"><p>更多消息</p></ConversationViewport>); expect(size.top).toBe(160);
    await waitFor(() => expect(screen.getByText('有新动态')).toBeVisible());
  });
  it('does not scroll away from a tool the reader explicitly expands, even if they were at the end', async () => {
    const { rerender } = render(<ConversationViewport changeKey="1"><button aria-expanded={false}>查看工具</button></ConversationViewport>);
    const { size } = measure(); fireEvent.click(screen.getByRole('button', { name: '查看工具' }));
    size.height = 1400; rerender(<ConversationViewport changeKey="1"><button aria-expanded>查看工具</button><pre>工具输出</pre></ConversationViewport>); resize();
    expect(size.top).toBe(700); expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible();
  });
  it('keeps a record in place when a live update regroups standalone messages into their turn', async () => {
    const { rerender } = render(<ConversationViewport changeKey="1"><p data-transcript-anchor="message:kept">正在读的记录</p></ConversationViewport>);
    const { viewport, size } = measure(); let recordTop = 500;
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return this === viewport ? { top: 0, bottom: 300 } as DOMRect : this.dataset.transcriptAnchor ? { top: recordTop - size.top, bottom: recordTop - size.top + 120 } as DOMRect : { top: 0, bottom: 0 } as DOMRect;
    });
    fireEvent.keyDown(viewport, { key: 'PageUp' }); size.top = 400; fireEvent.scroll(viewport);
    fireEvent(viewport, new Event('scrollend'));
    recordTop = 300; size.height = 800;
    rerender(<ConversationViewport changeKey="2"><section><div data-transcript-anchor="message:kept">正在读的记录</div><p>新消息</p></section></ConversationViewport>);
    expect(size.top).toBe(200); await waitFor(() => expect(screen.getByText('有新动态')).toBeVisible());
    // A layout clamp is not a new forward scroll gesture, even if it happens to land at the end.
    size.height = 500; fireEvent.scroll(viewport);
    size.height = 900; rerender(<ConversationViewport changeKey="3"><section><div data-transcript-anchor="message:kept">正在读的记录</div><p>更多新消息</p></section></ConversationViewport>);
    expect(size.top).toBe(200); expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible();
  });
  it('keeps the new-message control and keyboard navigation usable without ResizeObserver', async () => {
    vi.stubGlobal('ResizeObserver', undefined);
    const { rerender } = render(<ConversationViewport changeKey="1"><p>消息</p></ConversationViewport>);
    const { viewport, size } = measure(); fireEvent.wheel(viewport, { deltaY: -120 }); size.top = 100; fireEvent.scroll(viewport);
    size.height = 1400; rerender(<ConversationViewport changeKey="2"><p>新消息</p></ConversationViewport>);
    expect(size.top).toBe(100); fireEvent.click(await screen.findByRole('button', { name: '查看最新消息' })); expect(size.top).toBe(1100);
  });
  it('does not undo the older-history fallback when ResizeObserver reports the inserted content', () => {
    const earlier = { cursor: '20', loading: false, onLoad: vi.fn() };
    const { rerender } = render(<ConversationViewport changeKey="1" earlier={earlier}><p>没有记录标识的旧调用方</p></ConversationViewport>);
    const { viewport, size } = measure(); fireEvent.wheel(viewport, { deltaY: -120 }); size.top = 40; fireEvent.scroll(viewport);
    fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); rerender(<ConversationViewport changeKey="1" earlier={{ ...earlier, loading: true }}><p>没有记录标识的旧调用方</p></ConversationViewport>);
    size.height += 600; rerender(<ConversationViewport changeKey="1" earlier={{ ...earlier, cursor: '10' }}><p>更早</p><p>没有记录标识的旧调用方</p></ConversationViewport>);
    expect(size.top).toBe(640); resize(); expect(size.top).toBe(640);
  });
  it('resumes through a deliberate forward keyboard or scrollbar gesture, not a layout-generated scroll', async () => {
    render(<ConversationViewport changeKey="1"><pre tabIndex={0}>工具日志</pre><button>复制</button></ConversationViewport>);
    const { viewport, size } = measure(); fireEvent.keyDown(viewport, { key: ' ', shiftKey: true }); size.top = 250; fireEvent.scroll(viewport);
    expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible(); fireEvent.keyDown(viewport, { key: 'End' }); size.top = 700; fireEvent.scroll(viewport);
    expect(screen.getByRole('button', { name: '查看最新消息', hidden: true })).not.toBeVisible();
    fireEvent.pointerDown(viewport); size.top = 100; fireEvent.scroll(viewport); expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible();
    size.top = 700; fireEvent.scroll(viewport); expect(screen.getByRole('button', { name: '查看最新消息', hidden: true })).not.toBeVisible();
    fireEvent.pointerDown(screen.getByText('工具日志')); fireEvent.keyDown(screen.getByText('工具日志'), { key: 'Home' });
    size.height += 300; resize(); expect(size.top).toBe(700); expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible();
  });
  it('supports touch reading and forward scrolling without treating taps or horizontal wheels as new reading positions', async () => {
    render(<ConversationViewport changeKey="1"><p>消息</p></ConversationViewport>);
    const { viewport, size } = measure(); fireEvent.wheel(viewport, { deltaY: 0, deltaX: 40 }); fireEvent.touchMove(viewport, { touches: [] });
    expect(screen.getByRole('button', { name: '查看最新消息', hidden: true })).not.toBeVisible();
    fireEvent.touchStart(viewport, { touches: [{ clientY: 200 }] }); fireEvent.touchMove(viewport, { touches: [{ clientY: 280 }] }); size.top = 400; fireEvent.scroll(viewport);
    expect(await screen.findByRole('button', { name: '查看最新消息' })).toBeVisible(); fireEvent.touchMove(viewport, { touches: [{ clientY: 140 }] }); size.top = 700; fireEvent.scroll(viewport);
    expect(screen.getByRole('button', { name: '查看最新消息', hidden: true })).not.toBeVisible();
    fireEvent.wheel(viewport, { deltaY: -100 }); size.top = 600; fireEvent.scroll(viewport);
    fireEvent.wheel(viewport, { deltaY: 100 }); size.top = 700; fireEvent.scroll(viewport);
    expect(screen.getByRole('button', { name: '查看最新消息', hidden: true })).not.toBeVisible();
  });
});
