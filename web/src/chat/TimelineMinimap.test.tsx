import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { Fragment, useRef } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import TimelineMinimap from './TimelineMinimap';

const srcPath = (...segments: string[]) =>
  existsSync(resolve(process.cwd(), 'src', ...segments))
    ? resolve(process.cwd(), 'src', ...segments)
    : resolve(process.cwd(), 'web/src', ...segments);

type TestPrompt = { id: string; text: string; reply?: string };

function MinimapHarness({
  prompts,
  onNavigate,
}: {
  prompts: readonly TestPrompt[];
  onNavigate?: (target: HTMLElement | null, targetScrollTop: number) => void;
}) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  return (
    <div className="conversation-viewport-wrap chat-viewport-shell">
      <div ref={scrollRef} className="conversation-viewport" data-testid="viewport">
        <div className="transcript">
          {prompts.map(prompt => (
            <Fragment key={prompt.id}>
              <div className="transcript-entry">
                <article
                  className="chat-message user"
                  data-message-id={prompt.id}
                  data-transcript-anchor={`message:${prompt.id}`}
                >
                  <div className="message-content">
                    <p>{prompt.text}</p>
                  </div>
                </article>
              </div>
              {prompt.reply && (
                <div className="transcript-turn state-completed">
                  <div className="assistant-message-body">{prompt.reply}</div>
                </div>
              )}
            </Fragment>
          ))}
        </div>
      </div>
      <TimelineMinimap scrollContainerRef={scrollRef} visible onNavigate={onNavigate} />
    </div>
  );
}

function attachScrollMetrics(
  viewport: HTMLElement,
  promptTops: Record<string, number>,
  initialScrollTop: number,
) {
  const state = { scrollTop: initialScrollTop, scrollHeight: 1600, clientHeight: 400 };
  const scrollTo = vi.fn((options?: ScrollToOptions) => {
    if (typeof options?.top === 'number') {
      state.scrollTop = Math.max(0, Math.min(options.top, state.scrollHeight - state.clientHeight));
    }
  });
  Object.defineProperties(viewport, {
    clientWidth: { configurable: true, get: () => 800 },
    clientHeight: { configurable: true, get: () => state.clientHeight },
    scrollHeight: { configurable: true, get: () => state.scrollHeight },
    scrollTop: {
      configurable: true,
      get: () => state.scrollTop,
      set: (value: number) => {
        state.scrollTop = Math.max(0, Math.min(value, state.scrollHeight - state.clientHeight));
      },
    },
    scrollTo: { configurable: true, value: scrollTo },
  });
  vi.spyOn(viewport, 'getBoundingClientRect').mockImplementation(
    () => ({ top: 0, bottom: state.clientHeight, height: state.clientHeight, left: 0, right: 800, width: 800 } as DOMRect),
  );
  for (const [id, top] of Object.entries(promptTops)) {
    const node = viewport.querySelector<HTMLElement>(`[data-message-id="${id}"]`);
    if (node) {
      vi.spyOn(node, 'getBoundingClientRect').mockImplementation(
        () => ({ top: top - state.scrollTop, bottom: top - state.scrollTop + 48, height: 48, left: 32, right: 760, width: 728 } as DOMRect),
      );
    }
  }
  return { state, scrollTo };
}

function assertAllHoverRulesGuarded(css: string) {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, match => match.replace(/[^\n]/g, ' '));
  const lines = stripped.split('\n');
  const hoverMediaStack: boolean[] = [];
  let pendingHoverMedia = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (/@media[^{]*\(\s*hover\s*:\s*hover\s*\)/.test(line)) {
      pendingHoverMedia = true;
    }
    if (/:hover\b/.test(line)) {
      expect(
        hoverMediaStack.some(Boolean) || (pendingHoverMedia && line.includes('{')),
        `line ${i + 1} has unguarded :hover selector: ${line.trim()}`,
      ).toBe(true);
    }
    for (const ch of line) {
      if (ch === '{') {
        hoverMediaStack.push(pendingHoverMedia);
        pendingHoverMedia = false;
      } else if (ch === '}') {
        hoverMediaStack.pop();
      }
    }
  }
}

describe('TimelineMinimap', () => {
  it('does not render .prompt-dot-nav when there are 0 user prompts', () => {
    const { container } = render(<MinimapHarness prompts={[]} />);
    expect(container.querySelector('.prompt-dot-nav')).toBeNull();
    expect(screen.queryByRole('navigation', { name: '对话消息导航' })).not.toBeInTheDocument();
  });

  it('renders 1 active dot when there is a single user prompt and scrolls to it on click', () => {
    const onNavigate = vi.fn();
    const { container } = render(
      <MinimapHarness
        prompts={[{ id: 'u1', text: '总结这个仓库的核心架构', reply: '这是一段非常长的分析输出。' }]}
        onNavigate={onNavigate}
      />,
    );

    const nav = screen.getByRole('navigation', { name: '对话消息导航' });
    expect(nav).toHaveClass('prompt-dot-nav');
    const dots = nav.querySelectorAll<HTMLButtonElement>('.prompt-dot-item');
    expect(dots).toHaveLength(1);
    expect(dots[0]).toHaveAttribute('data-active', 'true');
    expect(dots[0]).toHaveAttribute('aria-current', 'location');
    expect(dots[0]).toHaveAttribute('aria-label', '跳转到第 1 条提问：总结这个仓库的核心架构');

    const viewport = screen.getByTestId('viewport');
    const { state, scrollTo } = attachScrollMetrics(viewport, { u1: 100 }, 900);

    fireEvent.click(dots[0]);

    expect(scrollTo).toHaveBeenCalledWith({ top: 76, behavior: 'smooth' });
    expect(state.scrollTop).toBe(76);
    expect(onNavigate).toHaveBeenCalledTimes(1);
    expect(onNavigate).toHaveBeenCalledWith(container.querySelector('[data-message-id="u1"]'), 76);
    expect(screen.getByRole('status')).toHaveTextContent('已跳转到第 1 条消息');
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('renders all dots cleanly for 2+ user prompts and switches active dot on navigation', () => {
    const onNavigate = vi.fn();
    render(
      <MinimapHarness
        prompts={[
          { id: 'u1', text: '第一个问题', reply: '第一条回答' },
          { id: 'u2', text: '第二个问题', reply: '第二条回答' },
          { id: 'u3', text: '第三个问题', reply: '第三条回答' },
        ]}
        onNavigate={onNavigate}
      />,
    );

    const nav = screen.getByRole('navigation', { name: '对话消息导航' });
    const dots = nav.querySelectorAll<HTMLButtonElement>('.prompt-dot-item');
    expect(dots).toHaveLength(3);
    expect(dots[0]).toHaveAttribute('aria-label', '跳转到第 1 条提问：第一个问题');
    expect(dots[1]).toHaveAttribute('aria-label', '跳转到第 2 条提问：第二个问题');
    expect(dots[2]).toHaveAttribute('aria-label', '跳转到第 3 条提问：第三个问题');

    const viewport = screen.getByTestId('viewport');
    const { state } = attachScrollMetrics(viewport, { u1: 80, u2: 520, u3: 1040 }, 0);

    fireEvent.click(dots[1]);

    expect(state.scrollTop).toBe(496);
    expect(dots[1]).toHaveAttribute('data-active', 'true');
    expect(dots[0]).not.toHaveAttribute('data-active');
    expect(onNavigate).toHaveBeenCalledTimes(1);
  });

  it('hides .prompt-dot-nav at the aligned 760px narrow viewport breakpoint', () => {
    vi.spyOn(window, 'matchMedia').mockImplementation(
      (query: string) =>
        ({
          media: query,
          matches: query === '(max-width: 760px)',
          onchange: null,
          addEventListener() {},
          removeEventListener() {},
          addListener() {},
          removeListener() {},
          dispatchEvent() {
            return true;
          },
        }) as MediaQueryList,
    );

    const { container } = render(
      <MinimapHarness
        prompts={[
          { id: 'u1', text: '第一条' },
          { id: 'u2', text: '第二条' },
        ]}
      />,
    );

    expect(container.querySelector('.prompt-dot-nav')).toBeNull();
  });

  it('enforces UI craft, strict CSP, tightened minimap spacing, and draggable conversation scrollbar rules', () => {
    const tsx = readFileSync(srcPath('chat', 'TimelineMinimap.tsx'), 'utf8');
    const minimapCss = readFileSync(srcPath('chat', 'timeline-minimap.css'), 'utf8');
    const chatCss = readFileSync(srcPath('chat', 'chat.css'), 'utf8');
    const workspaceCss = readFileSync(srcPath('styles', 'workspace.css'), 'utf8');

    // Strict CSP on TimelineMinimap.tsx
    expect(tsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(tsx).not.toMatch(/<style[\s>]/i);
    expect(tsx).not.toMatch(/\.css['"]/);

    // Token-only, <=500 weight, hover-guarded, tightened minimap CSS
    expect(minimapCss).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(minimapCss).not.toMatch(/\b(?:rgba?|hsla?)\s*\(/i);
    expect(minimapCss).not.toMatch(/font-weight\s*:\s*(?:[6-9]00|bold|semibold)/i);
    assertAllHoverRulesGuarded(minimapCss);
    expect(minimapCss).toContain('left: 6px;');
    expect(minimapCss).toContain('width: 22px;');
    expect(minimapCss).toContain('@media (max-width: 760px)');

    // Draggable main conversation scrollbar & single-edge gutter in chat.css
    expect(chatCss).not.toContain('scrollbar-gutter: stable both-edges');
    expect(chatCss).toContain('mask-clip: content-box;');
    expect(chatCss).toContain('.conversation-viewport::-webkit-scrollbar {');
    expect(chatCss).toContain('min-height: 44px;');
    expect(chatCss).toContain('.conversation-viewport::-webkit-scrollbar-thumb:active {');
    expect(chatCss).toContain('@supports not selector(::-webkit-scrollbar)');
    assertAllHoverRulesGuarded(chatCss);

    // Tightened split & studio viewport left padding in workspace.css
    expect(workspaceCss).toContain('padding-left: 34px; padding-right: 32px;');
    expect(workspaceCss).toContain('padding-left: 34px; padding-right: var(--space-4);');
  });
});
