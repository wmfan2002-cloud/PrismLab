/// <reference types="vite/client" />
import { act, fireEvent, render, renderHook, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { CoordinatorChoice, ExecutorChoices, type AgentChoiceOption } from './AgentChoice';
import ChatComposer from './ChatComposer';
import { ChatLayout, ConversationViewport, ConversationWelcome, useCollaborationSidebar } from './ChatLayout';
import ChatMessage, { safeExternalUrl } from './ChatMessage';
import CollaborationCard from './CollaborationCard';
import ProjectEntry from './ProjectEntry';
import chatStyles from './chat.css?raw';
import controlStyles from './chatControls.css?raw';
import { selectAgent } from '../test/agentSelect';

const options: AgentChoiceOption[] = [
  { id: 'code-review', name: '审查实例', runtimeLabel: 'Claude Code', detail: '原生配置' },
  { id: 'code-build', name: '实现实例', runtimeLabel: 'Codex', detail: '原生配置' },
  { id: 'missing', name: '另一个实例', runtimeLabel: 'Pi', disabled: true, unavailableReason: '尚未安装' },
];

describe('chat presentation components', () => {
  it('gives inline answer content a readable minimum in short windows while leaving controls outside the scrollable dock', () => {
    const stylesheet = document.createElement('style'); stylesheet.textContent = controlStyles; document.head.append(stylesheet);
    try {
      const short = [...stylesheet.sheet!.cssRules].find(rule => rule.type === CSSRule.MEDIA_RULE && (rule as CSSMediaRule).media.mediaText === '(max-height: 700px)') as CSSMediaRule;
      const rules = [...short.cssRules] as CSSStyleRule[]; const rule = (selector: string) => rules.find(item => item.selectorText === selector)!.style;
      expect(rule('.chat-main-stage:has(.composer-question-card) > .conversation-viewport-wrap').getPropertyValue('min-height')).toBe('80px');
      expect(rule('.chat-dock:has(> .composer-question-card)').getPropertyValue('overflow-y')).toBe('auto');
      expect(rule('.chat-dock > .composer-question-card').getPropertyValue('flex')).toBe('0 0 auto');
      expect(rule('.composer-question-card .modal-body').getPropertyValue('max-height')).toBe('min(240px, 36dvh)');
    } finally { stylesheet.remove(); }
  });
  it.each([390, 1280])('stacks active conversation controls above inline answers and the composer at width %s', width => {
    const stylesheet = document.createElement('style'); stylesheet.textContent = chatStyles + controlStyles; document.head.append(stylesheet);
    try {
      const { container } = render(<div style={{ width }}><ChatLayout title="实验讨论" conversation={<p>原有消息</p>} composer={<><section className="composer-question-card"><textarea aria-label="待答内容" defaultValue="保留答复"/></section><textarea aria-label="普通输入" defaultValue="保留草稿"/></>}
        executionControls={<div className="conversation-controls"><button>停止此对话</button></div>} collaboration={<p>任务</p>} collaborationOpen={false} onToggleCollaboration={vi.fn()}/></div>);
      const region = container.querySelector<HTMLElement>('.chat-composer-region')!; const dock = container.querySelector<HTMLElement>('.chat-dock')!;
      expect(getComputedStyle(region).display).toBe('flex'); expect(getComputedStyle(region).flexDirection).toBe('column'); expect(getComputedStyle(region).minWidth).toBe('0');
      expect(region.firstElementChild).toContainElement(screen.getByRole('button', { name: '停止此对话' })); expect(region.lastElementChild).toBe(dock);
      expect(getComputedStyle(dock).width).toBe('100%'); expect(getComputedStyle(dock).minWidth).toBe('0'); expect(dock).toContainElement(screen.getByLabelText('待答内容')); expect(dock).toContainElement(screen.getByLabelText('普通输入'));
    } finally { stylesheet.remove(); }
  });
  it('keeps the composer free of redundant storage copy when there is no disabled reason', () => {
    render(<ChatComposer value="" onChange={vi.fn()} onSend={vi.fn()} onStop={vi.fn()} canSend canStop={false}/>);
    expect(screen.getByLabelText('发送给主控的消息')).not.toHaveAttribute('aria-describedby');
    expect(screen.queryByText('消息与任务都保存在当前项目中。')).not.toBeInTheDocument();
  });
  it('keeps recovery instructions untruncated on touch screens while other process lines stay compact', () => {
    const stylesheet = document.createElement('style'); stylesheet.textContent = chatStyles; document.head.append(stylesheet);
    try {
      const mobile = [...stylesheet.sheet!.cssRules].filter(rule => rule.type === CSSRule.MEDIA_RULE && (rule as CSSMediaRule).media.mediaText === '(max-width: 760px)') as CSSMediaRule[];
      const rules = mobile.flatMap(rule => [...rule.cssRules]) as CSSStyleRule[];
      const compact = rules.find(rule => rule.selectorText === '.coordinator-process-text')!.style;
      const reason = rules.find(rule => rule.selectorText === '.coordinator-process.explain .coordinator-process-text')!.style;
      expect(compact.getPropertyValue('-webkit-line-clamp')).toBe('2');
      expect(reason.getPropertyValue('display')).toBe('block'); expect(reason.getPropertyValue('-webkit-line-clamp')).toBe('unset'); expect(reason.getPropertyValue('overflow')).toBe('visible');
    } finally { stylesheet.remove(); }
  });
  it('reserves a scrollable message area in short windows instead of reducing text size', () => {
    const stylesheet = document.createElement('style'); stylesheet.textContent = chatStyles; document.head.append(stylesheet);
    try {
      const short = [...stylesheet.sheet!.cssRules].find(rule => rule.type === CSSRule.MEDIA_RULE && (rule as CSSMediaRule).media.mediaText === '(max-height: 700px)') as CSSMediaRule;
      expect(short).toBeDefined(); const rules = [...short.cssRules] as CSSStyleRule[]; const rule = (selector: string) => rules.find(item => item.selectorText === selector)!.style;
      expect(rule('.chat-workspace').getPropertyValue('min-height')).toBe('0'); expect(rule('.chat-main').getPropertyValue('overflow-y')).toBe('auto');
      expect(rule('.conversation-viewport-wrap').getPropertyValue('min-height')).toBe('160px'); expect(rule('.conversation-viewport-wrap').getPropertyValue('flex')).toBe('1 0 160px');
      expect(rules.every(item => item.style.getPropertyValue('font-size') === '')).toBe(true);
    } finally { stylesheet.remove(); }
  });
  it('keeps the composer explanation accessible when an existing notice already gives the visible action', () => {
    render(<ChatComposer value="保留草稿" onChange={vi.fn()} onSend={vi.fn()} onStop={vi.fn()} canSend={false} canStop={false} disabledReason="主控会话待核对，请先查看恢复要求。" hideHelp/>);
    expect(screen.getByText('主控会话待核对，请先查看恢复要求。')).toHaveClass('sr-only'); expect(screen.getByLabelText('发送给主控的消息')).toHaveAccessibleDescription('主控会话待核对，请先查看恢复要求。');
  });
  it('permits either runtime as coordinator and multiple executors without assigning fixed roles', () => {
    const pick = vi.fn(); const executors = vi.fn(); const { rerender } = render(<><CoordinatorChoice options={options} value="" onChange={pick}/><ExecutorChoices options={options} selected={['code-review']} onChange={executors}/></>);
    selectAgent('主控', 'code-build'); expect(pick).toHaveBeenCalledWith('code-build');
    fireEvent.click(screen.getByRole('checkbox', { name: /实现实例/ })); expect(executors).toHaveBeenCalledWith(['code-review', 'code-build']);
    fireEvent.click(screen.getByRole('checkbox', { name: /审查实例/ })); expect(executors).toHaveBeenLastCalledWith([]); expect(screen.getByRole('checkbox', { name: /另一个实例/ })).toBeDisabled();
    rerender(<><CoordinatorChoice options={options} value="code-review" onChange={pick} disabled reason="仍有进行中的工作"/><ExecutorChoices options={[]} selected={[]} onChange={executors}/></>);
    expect(screen.getByLabelText('主控')).toBeDisabled(); expect(screen.getByText('仍有进行中的工作')).toBeVisible(); expect(screen.getByText('还没有已添加的助手')).toBeVisible();
  });
  it('submits only explicit messages and preserves IME composition and Shift+Enter', () => {
    const send = vi.fn(); const stop = vi.fn(); const change = vi.fn();
    const { rerender } = render(<ChatComposer value="讨论研究目标" onChange={change} onSend={send} onStop={stop} canSend canStop coordinatorLabel="审查实例"/>);
    const input = screen.getByLabelText('发送给主控的消息'); fireEvent.change(input, { target: { value: '新的消息' } }); expect(change).toHaveBeenCalledWith('新的消息', expect.any(Object));
    fireEvent.compositionStart(input); fireEvent.keyDown(input, { key: 'Enter' }); expect(send).not.toHaveBeenCalled(); fireEvent.compositionEnd(input);
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true }); expect(send).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter' }); expect(send).toHaveBeenCalledTimes(1); fireEvent.click(screen.getByLabelText('发送消息')); expect(send).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByLabelText('停止本轮')); expect(stop).toHaveBeenCalledTimes(1);
    rerender(<ChatComposer value="讨论研究目标" onChange={change} onSend={send} onStop={stop} canSend={false} canStop stopping disabledReason="正在等待问题答复"/>);
    expect(screen.getByLabelText('发送消息')).toBeDisabled(); expect(screen.getByLabelText('正在停止')).toBeDisabled(); expect(screen.getByText('正在等待问题答复')).toBeVisible();
  });
  it('locks an unresolved message and exposes the exact-request retry action', () => {
    const retry = vi.fn(); render(<ChatComposer value="未决消息" onChange={vi.fn()} onSend={vi.fn()} onStop={vi.fn()} canSend canStop={false} locked error="尚未确认送达" onRetry={retry}/>);
    expect(screen.getByLabelText('发送给主控的消息')).toBeDisabled(); expect(screen.getByLabelText('发送消息')).toBeDisabled();
    fireEvent.click(screen.getByText('重试原请求')); expect(retry).toHaveBeenCalled(); expect(screen.getByRole('alert')).toHaveTextContent('尚未确认送达');
  });
  it('renders agent markdown without executing HTML or automatically loading remote images', () => {
    const open = vi.fn(); const { container, rerender } = render(<ChatMessage author="审查实例" role="coordinator" content={'## 结果\n\n**结论**和[来源](https://example.com)\n\n<script>alert(1)</script>\n\n![证据](https://remote.invalid/private.png)\n\n```ts\nconst value = 1;\n```'} statusLabel="已返回" relatedWork="验证方法" onOpenWork={open}/>);
    expect(screen.getByRole('heading', { name: '结果' })).toBeVisible(); expect(container.querySelector('script')).toBeNull(); expect(container.querySelector('img')).toBeNull(); expect(screen.getByText('[图片：证据]')).toBeVisible();
    expect(screen.getByRole('link', { name: '来源' })).toHaveAttribute('rel', 'noopener noreferrer'); fireEvent.click(screen.getByText('查看任务 · 验证方法')); expect(open).toHaveBeenCalled();
    rerender(<ChatMessage author="你" role="user" content="<img src=x>"/>); expect(screen.getByText('<img src=x>')).toBeVisible(); expect(container.querySelector('img')).toBeNull();
    rerender(<ChatMessage author="Lab" role="system" content="等待用户答复"/>); expect(screen.getByText('等待用户答复')).toBeVisible();
  });
  it('treats unsafe or local links as inert text and never turns Agent content into Lab instructions', () => {
    const { container } = render(<ChatMessage author="主控" role="coordinator" content={'[网页](https://example.com/docs) [本机文件](file:///D:/secret.txt) [指令](javascript:alert%281%29) [应用路由](/api/v1/projects) [内联数据](data:text/plain,secret)\n\n`lab_dispatch({"goal":"fake"})`\n\n<button onclick="alert(1)">运行</button>'}/>);
    expect(screen.getAllByRole('link')).toHaveLength(1); expect(screen.getByRole('link', { name: '网页' })).toHaveAttribute('href', 'https://example.com/docs');
    expect(screen.getByText('本机文件')).not.toHaveAttribute('href');
    expect(screen.getByText('指令')).toHaveClass('message-inert-link');
    expect(screen.getByText('内联数据')).toHaveClass('message-inert-link');
    expect(screen.queryByRole('button', { name: '运行' })).not.toBeInTheDocument();
    expect(container.querySelector('.message-content button:not(.message-copy)')).toBeNull();
    expect(container.querySelector('[onclick]')).toBeNull();
    expect(screen.getByText('lab_dispatch({"goal":"fake"})').tagName).toBe('CODE');
    expect(safeExternalUrl('https://user:password@example.com')).toBe(''); expect(safeExternalUrl('not a URL')).toBe(''); expect(safeExternalUrl('mailto:user@example.com')).toBe(''); expect(safeExternalUrl('http://example.com')).toBe('http://example.com/');
  });
  it('renders only supplied worker state and expands its scoped detail', () => {
    const open = vi.fn(); const props = { title: '检查实验设置', instanceLabel: '分析实例', runtimeLabel: 'Codex', stateLabel: '待核对', tone: 'amber' as const, summary: '进程退出，尚未收到结果', messages: 2, logs: 3, artifacts: 1, onOpen: open };
    const { rerender } = render(<CollaborationCard {...props} open={false}><p>运行独立日志</p></CollaborationCard>);
    expect(screen.queryByText('运行独立日志')).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button')); expect(open).toHaveBeenCalled();
    rerender(<CollaborationCard {...props} open><p>运行独立日志</p></CollaborationCard>); expect(screen.getByText('运行独立日志')).toBeVisible(); expect(screen.getByRole('button')).toHaveAttribute('aria-expanded', 'true');
  });
  it('adds an optional latest-activity line without changing the authoritative state badge', () => {
    const props = { title: '复核检索实验', instanceLabel: '审查实例', stateLabel: '执行中', tone: 'teal' as const, open: false, onOpen: vi.fn() };
    const { container, rerender } = render(<CollaborationCard {...props}/>); expect(container.querySelector('.collaboration-activity')).toBeNull();
    rerender(<CollaborationCard {...props} activity="运行 npm test · 运行中" activityLive/>);
    const line = screen.getByText('运行 npm test · 运行中'); expect(line).toHaveAttribute('title', '运行 npm test · 运行中'); expect(line.parentElement).toHaveClass('collaboration-activity', 'live'); expect(screen.getByText('执行中')).toHaveClass('status-badge', 'teal');
    rerender(<CollaborationCard {...props} activity="读取 README.md · 已完成"/>); expect(screen.getByText('读取 README.md · 已完成').parentElement).not.toHaveClass('live'); expect(container.querySelector('[style]')).toBeNull();
  });
  it('shows the outputs action when registered materials or submitted artifacts exist without inventing inline counts', () => {
    const onOpenOutputs = vi.fn();
    const { rerender } = render(<CollaborationCard title="实验分析" instanceLabel="执行实例" stateLabel="执行中" open={false} onOpen={vi.fn()} artifacts={0} materials={2} onOpenOutputs={onOpenOutputs}/>);
    expect(screen.queryByTitle('产物')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看运行成果：实验分析' })); expect(onOpenOutputs).toHaveBeenCalledTimes(1);
    rerender(<CollaborationCard title="实验分析" instanceLabel="执行实例" stateLabel="执行中" open={false} onOpen={vi.fn()} artifacts={0} materials={0} onOpenOutputs={onOpenOutputs}/>);
    expect(screen.queryByRole('button', { name: '查看运行成果：实验分析' })).not.toBeInTheDocument();
    rerender(<CollaborationCard title="实验分析" instanceLabel="执行实例" stateLabel="执行中" open={false} onOpen={vi.fn()} artifacts={1} materials={0} onOpenOutputs={onOpenOutputs}/>);
    expect(screen.getByRole('button', { name: '查看运行成果：实验分析' })).toBeVisible();
  });
  it('offers older history only with a cursor and keeps the reader in place when it is prepended', () => {
    const load = vi.fn(); const props = { changeKey: '1', earlier: { cursor: '1001', loading: false, onLoad: load } };
    const { rerender } = render(<ConversationViewport {...props}><p>最近的记录</p></ConversationViewport>);
    const viewport = screen.getByLabelText('主对话消息'); let height = 900; Object.defineProperty(viewport, 'scrollHeight', { configurable: true, get: () => height }); Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 300 });
    viewport.scrollTop = 240; fireEvent.wheel(viewport, { deltaY: -120 }); fireEvent.scroll(viewport); fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); expect(load).toHaveBeenCalledTimes(1);
    rerender(<ConversationViewport {...props} earlier={{ ...props.earlier, loading: true }}><p>最近的记录</p></ConversationViewport>); expect(screen.getByRole('button', { name: '正在加载…' })).toBeDisabled();
    height = 1500; rerender(<ConversationViewport {...props} earlier={{ ...props.earlier, cursor: '700' }}><p>更早的记录</p><p>最近的记录</p></ConversationViewport>);
    expect(viewport.scrollTop).toBe(840);
    rerender(<ConversationViewport {...props} earlier={{ ...props.earlier, cursor: '700', error: '读取失败', disabled: true }}><p>最近的记录</p></ConversationViewport>);
    expect(screen.getByRole('alert')).toHaveTextContent('更早的记录没有载入，请重试。'); expect(screen.getByRole('button', { name: '重新加载' })).toBeDisabled();
    rerender(<ConversationViewport {...props} earlier={{ ...props.earlier, cursor: null }}><p>最近的记录</p></ConversationViewport>); expect(screen.queryByRole('button', { name: '加载更早记录' })).not.toBeInTheDocument();
  });
  it('keeps suggestion buttons as draft filling instead of fabricated messages', () => {
    const prompt = vi.fn(); const toggle = vi.fn();
    render(<ChatLayout title="研究项目" subtitle="原生主控对话" controls={<span>实例选择</span>} conversation={<ConversationViewport changeKey="empty" empty><ConversationWelcome onPrompt={prompt}/></ConversationViewport>} composer={<div>输入区</div>} collaboration={<div>尚无派工</div>} collaborationOpen onToggleCollaboration={toggle}/>);
    expect(screen.getByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '讨论研究想法' })); expect(prompt).toHaveBeenCalledWith('我有一个研究想法，想先和你讨论它是否值得验证。');
    fireEvent.click(screen.getByRole('button', { name: '拆分任务' })); expect(prompt).toHaveBeenLastCalledWith('请先了解当前项目，把工作拆成可以并行的任务，分给协作助手推进，并把结果汇总给我。');
    fireEvent.click(screen.getByRole('button', { name: '比较技术路线' })); expect(prompt).toHaveBeenLastCalledWith('请比较可行的技术路线，给出推荐与依据，并制定实现和实验计划。');
    fireEvent.click(screen.getByRole('button', { name: '整理研究成果' })); expect(prompt).toHaveBeenLastCalledWith('请整理现有结果与证据，找出报告或论文中需要补充和修改的内容。');
    fireEvent.click(screen.getByLabelText('关闭右栏')); expect(toggle).toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '收起右栏' })).toBeVisible();
  });
  it('does not jump away from an earlier message while new messages arrive', async () => {
    const { rerender } = render(<ConversationViewport changeKey="1"><p>旧消息</p></ConversationViewport>);
    const viewport = screen.getByLabelText('主对话消息'); Object.defineProperty(viewport, 'scrollHeight', { configurable: true, value: 1000 }); Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 300 }); viewport.scrollTop = 100;
    fireEvent.wheel(viewport, { deltaY: -120 }); fireEvent.scroll(viewport); rerender(<ConversationViewport changeKey="2"><p>新消息</p></ConversationViewport>); expect(viewport.scrollTop).toBe(100);
    fireEvent.click(await screen.findByRole('button', { name: '查看最新消息' })); expect(viewport.scrollTop).toBe(1000);
  });
  it('keeps the empty welcome at the top and starts following only actual messages', () => {
    const height = vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockReturnValue(1000);
    const { rerender } = render(<ConversationViewport changeKey="empty" empty><ConversationWelcome onPrompt={vi.fn()}/></ConversationViewport>);
    const viewport = screen.getByLabelText('主对话消息'); expect(viewport.scrollTop).toBe(0);
    rerender(<ConversationViewport changeKey="empty-refreshed" empty><ConversationWelcome onPrompt={vi.fn()}/></ConversationViewport>);
    expect(viewport.scrollTop).toBe(0); expect(screen.queryByRole('button', { name: '查看最新消息' })).not.toBeInTheDocument();
    rerender(<ConversationViewport changeKey="first-message"><p>第一条实际消息</p></ConversationViewport>);
    expect(viewport.scrollTop).toBe(1000);
    height.mockRestore();
  });
  it('keeps an overlay sidebar closed initially and only closes narrow overlays on closeOverlay', () => {
    const media = { matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() };
    vi.spyOn(window, 'matchMedia').mockReturnValue(media as unknown as MediaQueryList);
    const { result } = renderHook(() => useCollaborationSidebar(true));
    expect(result.current.open).toBe(false);
    act(() => result.current.toggle()); expect(result.current.open).toBe(true);
    act(() => result.current.closeOverlay()); expect(result.current.open).toBe(false);
    media.matches = false;
    const desktop = renderHook(() => useCollaborationSidebar(false)); expect(desktop.result.current.open).toBe(false);
    act(() => desktop.result.current.reveal()); expect(desktop.result.current.open).toBe(true);
    act(() => desktop.result.current.closeOverlay()); expect(desktop.result.current.open).toBe(true);
    const restored = renderHook(() => useCollaborationSidebar(true)); expect(restored.result.current.open).toBe(true);
    act(() => restored.result.current.close()); expect(restored.result.current.open).toBe(false);
  });
  it('opens registered projects or registers the user-entered directory only on explicit action', () => {
    const open = vi.fn(); const register = vi.fn(); const retry = vi.fn(); const { rerender } = render(<ProjectEntry projects={[{ id: 'p1', name: '研究项目', directory: 'D:\\projects\\research', statusLabel: '已登记' }]} onOpen={open} onRegister={register}/>);
    expect(open).not.toHaveBeenCalled(); expect(register).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: /研究项目/ })); expect(open).toHaveBeenCalledWith('p1');
    fireEvent.change(screen.getByLabelText('已有目录路径'), { target: { value: ' D:\\projects\\new ' } }); fireEvent.click(screen.getByRole('button', { name: '打开项目' })); expect(register).toHaveBeenCalledWith('D:\\projects\\new');
    rerender(<ProjectEntry projects={[]} onOpen={open} onRegister={register} locked error="尚未确认登记结果" onRetry={retry}/>);
    expect(screen.getByLabelText('已有目录路径')).toHaveValue(' D:\\projects\\new '); expect(screen.getByLabelText('已有目录路径')).toBeDisabled(); fireEvent.click(screen.getByText('重试原请求')); expect(retry).toHaveBeenCalled();
  });
});
