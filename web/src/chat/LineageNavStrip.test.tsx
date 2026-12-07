import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import LineageNavStrip, {
  LINEAGE_ISOLATION_NOTE,
  LINEAGE_ISOLATION_TOOLTIP,
  buildLineageBreadcrumb,
  type LineageNodeRef,
} from './LineageNavStrip';

function node(id: string, title = id, extra: Partial<LineageNodeRef> = {}): LineageNodeRef {
  return { conversationId: id, title, ...extra };
}

function chain(ids: readonly string[]): LineageNodeRef[] {
  return ids.map(id => node(id, `对话 ${id}`));
}

const sourcePath = (name: string) => existsSync(resolve(process.cwd(), 'src/chat', name))
  ? resolve(process.cwd(), 'src/chat', name)
  : resolve(process.cwd(), 'web/src/chat', name);

describe('LineageNavStrip', () => {
  it('renders nothing for an unbranched conversation', () => {
    const { container } = render(
      <LineageNavStrip current={node('solo', '普通对话')} ancestors={[]} childrenForks={[]} onNavigate={vi.fn()} />,
    );

    expect(container).toBeEmptyDOMElement();
    expect(screen.queryByRole('navigation', { name: '对话血缘' })).not.toBeInTheDocument();
  });

  it('shows the parent chain and navigates when an ancestor is clicked', async () => {
    const user = userEvent.setup();
    const onNavigate = vi.fn();
    render(
      <LineageNavStrip
        current={node('c3', '当前对话')}
        ancestors={[node('c1', '根对话'), node('c2', '父对话')]}
        childrenForks={[]}
        onNavigate={onNavigate}
      />,
    );

    const nav = screen.getByRole('navigation', { name: '对话血缘' });
    expect(nav).toBeInTheDocument();
    expect(within(nav).getByText('当前对话')).toHaveAttribute('aria-current', 'page');
    expect(within(nav).queryByRole('button', { name: '当前对话' })).not.toBeInTheDocument();

    await user.click(within(nav).getByRole('button', { name: '根对话' }));
    expect(onNavigate).toHaveBeenLastCalledWith('c1');

    await user.click(within(nav).getByRole('button', { name: '父对话' }));
    expect(onNavigate).toHaveBeenLastCalledWith('c2');
  });

  it('collapses deep chains but keeps root, direct parent and current', async () => {
    const user = userEvent.setup();
    const onNavigate = vi.fn();
    const ancestors = chain(['c0', 'c1', 'c2', 'c3', 'c4']);
    const current = node('c5', '对话 c5');

    expect(buildLineageBreadcrumb(ancestors, current).map(item =>
      item.kind === 'gap' ? `…${item.hidden}` : item.node.conversationId,
    )).toEqual(['c0', '…3', 'c4', 'c5']);

    expect(buildLineageBreadcrumb(ancestors, current, 4).map(item =>
      item.kind === 'gap' ? `…${item.hidden}` : item.node.conversationId,
    )).toEqual(['c0', '…2', 'c3', 'c4', 'c5']);

    // A caller asking for a single node still gets root + direct parent + current.
    expect(buildLineageBreadcrumb(chain(['c0', 'c1']), node('c2'), 1).map(item =>
      item.kind === 'gap' ? '…' : item.node.conversationId,
    )).toEqual(['c0', 'c1', 'c2']);

    render(
      <LineageNavStrip current={current} ancestors={ancestors} childrenForks={[]} onNavigate={onNavigate} />,
    );

    expect(screen.getByRole('button', { name: '对话 c0' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '对话 c4' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '对话 c2' })).not.toBeInTheDocument();
    expect(screen.getByText('省略 3 层祖先')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '对话 c0' }));
    await user.click(screen.getByRole('button', { name: '对话 c4' }));
    expect(onNavigate.mock.calls.map(call => call[0])).toEqual(['c0', 'c4']);
  });

  it('lists direct child forks with status, navigates on selection and closes on Escape', async () => {
    const user = userEvent.setup();
    const onNavigate = vi.fn();
    render(
      <LineageNavStrip
        current={node('c2', '当前对话')}
        ancestors={[node('c1', '原对话')]}
        childrenForks={[
          node('f1', '分支一', { status: 'running' }),
          node('f2', '分支二', { status: 'needs_user' }),
          node('f3', '分支三'),
        ]}
        onNavigate={onNavigate}
      />,
    );

    const trigger = screen.getByRole('button', { name: /分支 \(3\)/ });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(trigger).toHaveAttribute('data-attention', 'needs_user');
    expect(trigger).toHaveTextContent('1 个分支待你处理');

    await user.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');

    const menu = screen.getByRole('menu', { name: '子分支对话' });
    expect(within(menu).getAllByRole('menuitem')).toHaveLength(3);
    expect(within(menu).getByRole('menuitem', { name: /分支一/ })).toHaveTextContent('运行中');
    expect(within(menu).getByRole('menuitem', { name: /分支二/ })).toHaveTextContent('待你处理');
    await waitFor(() => expect(within(menu).getAllByRole('menuitem')[0]).toHaveFocus());

    await user.click(within(menu).getByRole('menuitem', { name: /分支二/ }));
    expect(onNavigate).toHaveBeenCalledWith('f2');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();

    await user.click(trigger);
    expect(screen.getByRole('menu')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    await waitFor(() => expect(trigger).toHaveFocus());

    // Outside click closes too.
    await user.click(trigger);
    expect(screen.getByRole('menu')).toBeInTheDocument();
    await user.click(document.body);
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
  });

  it('names the fork source and states Lab session isolation', () => {
    render(
      <LineageNavStrip
        current={node('c2', '新分支', { forkSourceLabel: '第 4 轮 · 数据表草稿' })}
        ancestors={[node('c1', '原对话')]}
        childrenForks={[]}
        onNavigate={vi.fn()}
      />,
    );

    expect(screen.getByText('分叉自 · 第 4 轮 · 数据表草稿')).toBeInTheDocument();
    expect(screen.getByTitle(LINEAGE_ISOLATION_TOOLTIP)).toBeInTheDocument();
    expect(screen.getByText(LINEAGE_ISOLATION_NOTE)).toBeInTheDocument();
  });

  it('returns focus to the trigger on Shift+Tab without stepping past it', async () => {
    const user = userEvent.setup();
    render(
      <LineageNavStrip
        current={node('c2', '当前对话')}
        ancestors={[node('c1', '原对话')]}
        childrenForks={[node('f1', '分支一', { status: 'idle' })]}
        onNavigate={vi.fn()}
      />,
    );
    const trigger = screen.getByRole('button', { name: /分支 \(1\)/ });
    await user.click(trigger);
    const item = within(screen.getByRole('menu')).getByRole('menuitem');
    await waitFor(() => expect(item).toHaveFocus());

    expect(fireEvent.keyDown(item, { key: 'Tab', shiftKey: true })).toBe(false);
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });

  it('leaves Escape to a modal, an IME composition and surrounding cards', async () => {
    const user = userEvent.setup();
    const outerKeyDown = vi.fn();
    render(
      <div onKeyDown={outerKeyDown}>
        <LineageNavStrip
          current={node('c2', '当前对话')}
          ancestors={[node('c1', '原对话')]}
          childrenForks={[node('f1', '分支一', { status: 'idle' })]}
          onNavigate={vi.fn()}
        />
      </div>,
    );
    const trigger = screen.getByRole('button', { name: /分支 \(1\)/ });
    await user.click(trigger);
    await waitFor(() => expect(within(screen.getByRole('menu')).getByRole('menuitem')).toHaveFocus());

    const modal = document.createElement('div');
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    document.body.appendChild(modal);
    await user.keyboard('{Escape}');
    expect(screen.getByRole('menu')).toBeInTheDocument();
    modal.remove();

    fireEvent.keyDown(document, { key: 'Escape', isComposing: true });
    fireEvent.keyDown(document, { key: 'Escape', keyCode: 229 });
    expect(screen.getByRole('menu')).toBeInTheDocument();

    const leakedWhileGuarded = outerKeyDown.mock.calls.length;
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(outerKeyDown).toHaveBeenCalledTimes(leakedWhileGuarded);
  });

  it('states Lab session isolation for a parent that only has child forks', () => {
    render(
      <LineageNavStrip
        current={node('c1', '原对话')}
        ancestors={[]}
        childrenForks={[node('f1', '分支一', { status: 'idle' })]}
        onNavigate={vi.fn()}
      />,
    );

    expect(screen.getByText(LINEAGE_ISOLATION_NOTE)).toBeInTheDocument();
    expect(screen.queryByText(/分叉自/)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /分支 \(1\)/ })).not.toHaveAttribute('data-attention');
  });

  it('keeps the source label and isolation note visible for an orphaned fork whose parent was deleted', () => {
    render(
      <LineageNavStrip
        current={node('c2', '独立分支', { forkSourceLabel: '方案对比' })}
        ancestors={[]}
        childrenForks={[]}
        onNavigate={vi.fn()}
      />,
    );

    expect(screen.getByRole('navigation', { name: '对话血缘' })).toBeInTheDocument();
    expect(screen.getByText('分叉自 · 方案对比')).toBeInTheDocument();
    expect(screen.getByText(LINEAGE_ISOLATION_NOTE)).toBeInTheDocument();
  });

  it('stays CSP-safe and leaves CSS registration to the central stylesheet', () => {
    const { container } = render(
      <LineageNavStrip
        current={node('c2', '新分支', { forkSourceLabel: '第 4 轮' })}
        ancestors={[node('c1', '原对话')]}
        childrenForks={[node('f1', '分支一', { status: 'running' })]}
        onNavigate={vi.fn()}
      />,
    );

    expect(container.innerHTML).not.toContain('style=');

    for (const file of ['LineageNavStrip.tsx', 'lineage-nav-strip.css']) {
      const text = readFileSync(sourcePath(file), 'utf8');
      expect(text).not.toContain('style={');
      expect(text).not.toContain('<style');
      expect(text).not.toContain('dangerouslySetInnerHTML');
    }

    const component = readFileSync(sourcePath('LineageNavStrip.tsx'), 'utf8');
    expect(component).not.toMatch(/from\s+['"][^'"]*\.css['"]/);
    expect(component).not.toMatch(/import\s+['"][^'"]*\.css['"]/);
  });
});
