import { act, fireEvent, render, screen } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { materialReadingKey, useReadingScroll, type MaterialReadingState } from './reading';

const observers: { notify: () => void; disconnect: ReturnType<typeof vi.fn> }[] = [];
beforeEach(() => {
  observers.length = 0;
  vi.stubGlobal('ResizeObserver', class {
    disconnect = vi.fn(); observe = vi.fn();
    constructor(notify: () => void) { observers.push({ notify, disconnect: this.disconnect }); }
  });
});
afterEach(() => vi.unstubAllGlobals());
function resize() { act(() => { for (const item of observers) if (!item.disconnect.mock.calls.length) item.notify(); }); }
function Reader({ memory, scope = 'body', visible = true, ready = true, anchors }: { memory?: MaterialReadingState; scope?: string; visible?: boolean; ready?: boolean; anchors?: string }) {
  const viewport = useRef<HTMLDivElement>(null); const content = useRef<HTMLDivElement>(null);
  const scroll = useReadingScroll({ viewport, content, state: memory, scope, visible, ready, anchors });
  return <><button onClick={scroll.start}>回到开头</button><span>{scroll.away ? '正在阅读中段' : '开头'}</span><div ref={viewport} role="region" aria-label="资料阅读" tabIndex={0} hidden={!visible} {...scroll.events}><div ref={content}><p>开篇</p><p>方法</p><p>证据</p></div></div></>;
}
function geometry() {
  const element = screen.getByLabelText('资料阅读');
  const size = { height: 1200, client: 300, top: 0, left: 0, blocks: [0, 150, 450] };
  Object.defineProperties(element, {
    scrollHeight: { configurable: true, get: () => size.height }, clientHeight: { configurable: true, get: () => size.client },
    scrollTop: { configurable: true, get: () => size.top, set: (value: number) => { size.top = Math.max(0, Math.min(value, Math.max(0, size.height - size.client))); } },
    scrollLeft: { configurable: true, get: () => size.left, set: (value: number) => { size.left = value; } },
  });
  vi.spyOn(element, 'getBoundingClientRect').mockImplementation(() => ({ top: 50, bottom: 50 + size.client, height: size.client } as DOMRect));
  [...element.querySelectorAll('p')].forEach((node, index) => vi.spyOn(node, 'getBoundingClientRect').mockImplementation(() => ({ top: 50 + size.blocks[index] - size.top, bottom: 150 + size.blocks[index] - size.top, height: 100 } as DOMRect)));
  return { element, size };
}

describe('exact material reading state', () => {
  it('includes project, conversation, material and exact string version in its identity', () => {
    const ref = { material_id: 'm:a', version: '9007199254740993' };
    expect(JSON.parse(materialReadingKey('p', undefined, ref))).toEqual(['p', 'default', 'm:a', ref.version]);
    expect(materialReadingKey('p', 'b', ref)).not.toBe(materialReadingKey('p:b', undefined, ref));
    expect(materialReadingKey('p', 'b', ref)).not.toBe(materialReadingKey('p', 'b', { ...ref, version: '9007199254740994' }));
  });
  it('restores the same paragraph offset after the saved version wraps at another width', () => {
    const memory: MaterialReadingState = { key: 'exact', positions: { body: { top: 360, left: 70, anchor: 2, offset: -30 } } };
    const view = render(<Reader memory={memory} ready={false} anchors="p"/>); const { size } = geometry();
    view.rerender(<Reader memory={memory} anchors="p"/>);
    expect(size.top).toBe(480); expect(size.left).toBe(70); expect(screen.getByText('证据').getBoundingClientRect().top).toBe(20);
    expect(memory.positions.body.anchor).toBe(2); expect(memory.positions.body.offset).toBe(-30);
  });
  it('waits for an image or PDF to acquire its height without recording a clamped zero', () => {
    const memory: MaterialReadingState = { key: 'exact', positions: { body: { top: 600, left: 40 } } };
    const view = render(<Reader memory={memory}/>); const { element, size } = geometry(); size.height = 200; resize();
    expect(size.top).toBe(0); fireEvent.scroll(element); expect(memory.positions.body.top).toBe(600);
    size.height = 1500; resize(); expect(size.top).toBe(600); expect(size.left).toBe(40);
    view.unmount(); expect(observers.every(item => item.disconnect.mock.calls.length === 1)).toBe(true);
    size.top = 0; act(() => { observers.forEach(item => item.notify()); }); expect(size.top).toBe(0);
  });
  it.each(['wheel', 'pointer', 'keyboard'])('lets a %s gesture cancel pending restoration while content loads', gesture => {
    const memory: MaterialReadingState = { key: 'exact', positions: { body: { top: 600, left: 0 } } };
    const view = render(<Reader memory={memory} ready={false}/>); const { element, size } = geometry();
    if (gesture === 'wheel') fireEvent.wheel(element); else if (gesture === 'pointer') fireEvent.pointerDown(element); else fireEvent.keyDown(element, { key: 'PageDown' });
    view.rerender(<Reader memory={memory}/>); resize(); expect(size.top).toBe(0);
    size.top = 160; fireEvent.scroll(element); expect(memory.positions.body.top).toBe(160);
  });
  it('ignores hidden scroll events and restores only the newly visible reader scope', () => {
    const memory: MaterialReadingState = { key: 'exact', positions: { body: { top: 300, left: 20 }, table: { top: 90, left: 180 } } };
    const view = render(<Reader memory={memory} visible={false}/>); const { element, size } = geometry();
    size.top = 47; fireEvent.scroll(element); resize(); expect(memory.positions.body.top).toBe(300);
    view.rerender(<Reader memory={memory}/>); expect(size.top).toBe(300); expect(size.left).toBe(20);
    view.rerender(<Reader memory={memory} scope="table"/>); expect(size.top).toBe(90); expect(size.left).toBe(180);
    view.rerender(<Reader memory={memory} scope="new-version"/>); expect(size.top).toBe(0); expect(size.left).toBe(0); expect(memory.positions.body.top).toBe(300);
  });
  it('falls back to the saved scroll position if an anchor is unavailable and offers an explicit return to the start', () => {
    const memory: MaterialReadingState = { key: 'exact', positions: { body: { top: 220, left: 12, anchor: 99 } } };
    const view = render(<Reader memory={memory} ready={false} anchors="p"/>); const { element, size } = geometry();
    view.rerender(<Reader memory={memory} anchors="p"/>); expect(size.top).toBe(220);
    fireEvent.click(screen.getByRole('button', { name: '回到开头' })); expect(size.top).toBe(0); expect(size.left).toBe(0); expect(element).toHaveFocus(); expect(memory.positions.body).toEqual({ top: 0, left: 0 });
  });
  it('keeps local callers usable without shared state or ResizeObserver', () => {
    vi.stubGlobal('ResizeObserver', undefined); const view = render(<Reader/>); const { element, size } = geometry();
    size.top = 170; fireEvent.scroll(element); expect(screen.getByText('正在阅读中段')).toBeVisible();
    view.rerender(<Reader visible={false}/>); size.top = 0; view.rerender(<Reader/>); expect(size.top).toBe(170);
    fireEvent.keyDown(element, { key: 'Tab' }); expect(size.top).toBe(170);
  });
});
