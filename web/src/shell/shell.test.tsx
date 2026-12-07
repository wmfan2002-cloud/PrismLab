/// <reference types="vite/client" />
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ClipboardList, MessageSquare } from 'lucide-react';
import { ConnectionState } from './Connection';
import { NavList, NavigationMenu, NavSection, requestNavigation, requestNavigationAfterClose, useNavigationRequests } from './Navigation';
import navigationStyles from '../styles/navigation-groups.css?raw';
import { LabActivityContext } from '../labActivity';

describe('application shell', () => {
  it('keeps mobile chat menus end-aligned to prevent right-edge overflow without changing desktop or sidebar alignment', () => {
    const stylesheet = document.createElement('style'); stylesheet.textContent = navigationStyles; document.head.append(stylesheet);
    try {
      const all = [...stylesheet.sheet!.cssRules];
      const base = all.filter(rule => rule.type === CSSRule.STYLE_RULE) as CSSStyleRule[];
      const panel = base.find(rule => rule.selectorText === '.navigation-menu-panel')!.style;
      expect(panel.getPropertyValue('right')).toBe('0'); expect(panel.getPropertyValue('width')).toBe('240px'); expect(panel.getPropertyValue('max-width')).toBe('calc(100vw - 32px)');
      const mobile = all.find(rule => rule.type === CSSRule.MEDIA_RULE && (rule as CSSMediaRule).media.mediaText === '(max-width: 760px)') as CSSMediaRule;
      const chat = ([...mobile.cssRules] as CSSStyleRule[]).find(rule => rule.selectorText === '.chat-context-actions .navigation-menu-panel')!.style;
      expect(chat.getPropertyValue('left')).toBe('auto'); expect(chat.getPropertyValue('right')).toBe('0');
      expect(base.some(rule => rule.selectorText === '.chat-context-actions .navigation-menu-panel')).toBe(false);
    } finally { stylesheet.remove(); }
  });
  it('collapses a domain without unmounting its state and exposes its current location and count', () => {
    const toggle = vi.fn();
    const props = { label: '对话', icon: MessageSquare, current: '方法探索', count: 2, onToggle: toggle };
    const { rerender } = render(<NavSection {...props} expanded><input aria-label="保留的导航草稿"/></NavSection>);
    const input = screen.getByLabelText('保留的导航草稿'); fireEvent.change(input, { target: { value: '保留输入' } });
    rerender(<NavSection {...props} expanded={false}><input aria-label="保留的导航草稿"/></NavSection>);
    const trigger = screen.getByRole('button', { name: '对话' }); expect(trigger).toHaveAttribute('aria-expanded', 'false'); expect(trigger).toHaveTextContent('方法探索'); expect(trigger).toHaveTextContent('2');
    expect(input.isConnected).toBe(true); expect(input).not.toBeVisible(); fireEvent.click(trigger); expect(toggle).toHaveBeenCalledOnce();
    rerender(<NavSection {...props} expanded disabled><input aria-label="保留的导航草稿"/></NavSection>);
    expect(input).toBeVisible(); expect(input).toHaveValue('保留输入'); fireEvent.click(trigger); expect(toggle).toHaveBeenCalledOnce();
  });
  it('keeps grouped menus keyboard-accessible, dismisses locally, and restores the persistent trigger', () => {
    const select = vi.fn(); const outerKey = vi.fn();
    render(<div onKeyDown={outerKey}><NavigationMenu label="对话工具"><h3>当前对话</h3><button disabled>不可用</button><button onClick={select}>进展</button><h3>资料</h3><button>本对话资料</button></NavigationMenu><button>外部操作</button></div>);
    const trigger = screen.getByRole('button', { name: '对话工具' }); fireEvent.click(trigger);
    const first = screen.getByRole('button', { name: '进展' }); expect(first).toHaveFocus(); expect(trigger).toHaveAttribute('aria-expanded', 'true');
    fireEvent.keyDown(first, { key: 'Escape' }); expect(outerKey).not.toHaveBeenCalled(); expect(trigger).toHaveFocus(); expect(trigger).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(trigger); fireEvent.click(screen.getByRole('button', { name: '进展' })); expect(select).toHaveBeenCalledOnce(); expect(trigger).toHaveFocus(); expect(screen.queryByRole('button', { name: '进展' })).not.toBeInTheDocument();
    fireEvent.click(trigger); fireEvent.pointerDown(screen.getByRole('button', { name: '外部操作' })); expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });
  it('does not open a disabled grouped menu', () => {
    render(<NavigationMenu label="对话工具" disabled><button>进展</button></NavigationMenu>);
    const trigger = screen.getByRole('button', { name: '对话工具' }); fireEvent.click(trigger); expect(trigger).toBeDisabled(); expect(trigger).toHaveAttribute('aria-expanded', 'false'); expect(screen.queryByRole('button', { name: '进展' })).not.toBeInTheDocument();
  });
  it('renders navigation entries from data, marking the current page and honouring disabled entries', () => {
    const chat = vi.fn(); const tasks = vi.fn();
    render(<NavList items={[{ id: 'chat', label: '主聊天', icon: MessageSquare, active: true, onSelect: chat }, { id: 'tasks', label: '任务管理', icon: ClipboardList, disabled: true, onSelect: tasks }]}/>);
    expect(screen.getByRole('navigation', { name: '工作台导航' })).toBeVisible();
    const current = screen.getByRole('button', { name: '主聊天' }); expect(current).toHaveAttribute('aria-current', 'page'); expect(current).toHaveClass('active'); fireEvent.click(current); expect(chat).toHaveBeenCalled();
    const locked = screen.getByRole('button', { name: '任务管理' }); expect(locked).toBeDisabled(); expect(locked).not.toHaveAttribute('aria-current');
  });
  it('reports whether a navigation request was followed and repeats a closing dialog\'s request only briefly', () => {
    vi.useFakeTimers(); let accept = false; const seen: string[] = [];
    const listener = (event: Event) => { seen.push(String((event as CustomEvent).detail)); if (accept) event.preventDefault(); };
    window.addEventListener('prismlab:navigate', listener);
    try {
      expect(requestNavigation('page')).toBe(false); accept = true; expect(requestNavigation('page')).toBe(true);
      // Deferred past the dialog's closing render, then stopped as soon as the shell follows it.
      seen.length = 0; accept = false; requestNavigationAfterClose('page', 5, 10); expect(seen).toEqual([]);
      vi.advanceTimersByTime(0); expect(seen).toHaveLength(1); accept = true; vi.advanceTimersByTime(10); expect(seen).toHaveLength(2);
      vi.advanceTimersByTime(200); expect(seen).toHaveLength(2);
      // A lock that stays (an enclosing flow) drops the request after the bounded attempts.
      seen.length = 0; accept = false; requestNavigationAfterClose('page', 3, 10); vi.advanceTimersByTime(1000); expect(seen).toEqual(['page', 'page', 'page']);
    } finally { window.removeEventListener('prismlab:navigate', listener); vi.useRealTimers(); }
  });
  it('keeps the connection text available even where only the dot is shown', () => {
    const { rerender, container } = render(<ConnectionState connection="connected" active/>);
    expect(screen.getByText('本地服务已连接')).toHaveClass('connection-label'); expect(container.firstChild).toHaveClass('connection-state', 'connected');
    rerender(<ConnectionState connection="disconnected" active/>); expect(screen.getByText('连接中断')).toBeVisible();
    rerender(<ConnectionState connection="connected" active={false}/>); expect(screen.getByText('已保留页面')).toBeVisible();
  });
  it('names a confirmed ended backend without presenting it as a connection failure', () => {
    const { container } = render(<LabActivityContext.Provider value={{ active: false, serviceEnded: true, openExit: vi.fn(), work: vi.fn() }}><ConnectionState connection="connected" active={false}/></LabActivityContext.Provider>);
    expect(screen.getByText('后台已结束')).toBeVisible(); expect(screen.queryByText('连接中断')).not.toBeInTheDocument();
    expect(container.firstChild).toHaveClass('ended'); expect(container.firstChild).not.toHaveClass('connected');
  });
  it('drops an expired dialog navigation instead of redirecting later when a busy event loop finally resumes', () => {
    vi.useFakeTimers(); vi.setSystemTime(0); let accept = false; const seen: string[] = [];
    const listener = (event: Event) => { seen.push(String((event as CustomEvent).detail)); if (accept) event.preventDefault(); };
    window.addEventListener('prismlab:navigate', listener);
    try {
      requestNavigationAfterClose('page', 5, 10); vi.advanceTimersByTime(0); expect(seen).toEqual(['page']);
      vi.setSystemTime(1000); accept = true; vi.advanceTimersByTime(100);
      expect(seen).toEqual(['page']);
    } finally { window.removeEventListener('prismlab:navigate', listener); vi.useRealTimers(); }
  });
  it('cancels active retry timers when useNavigationRequests unmounts or AbortSignal aborts', () => {
    vi.useFakeTimers();
    const seen: string[] = [];
    const onResult = vi.fn();
    function ShellHost() {
      useNavigationRequests(id => { seen.push(id); return false; });
      return null;
    }
    try {
      const view = render(<ShellHost />);
      requestNavigationAfterClose('settings', 10, 25, { onResult });
      vi.advanceTimersByTime(0);
      expect(seen).toEqual(['settings']);
      view.unmount();
      vi.advanceTimersByTime(1000);
      expect(seen).toEqual(['settings']);
      expect(onResult).not.toHaveBeenCalled();

      const controller = new AbortController();
      const clearSpy = vi.spyOn(window, 'clearTimeout');
      requestNavigationAfterClose('settings', 10, 25, { signal: controller.signal, onResult });
      const beforeAbort = clearSpy.mock.calls.length;
      controller.abort();
      expect(clearSpy.mock.calls.length).toBeGreaterThan(beforeAbort);
      vi.advanceTimersByTime(1000);
      expect(onResult).not.toHaveBeenCalled();
    } finally {
      vi.restoreAllMocks();
      vi.useRealTimers();
    }
  });
});
