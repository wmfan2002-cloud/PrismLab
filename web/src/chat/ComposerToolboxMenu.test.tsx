import { useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { ResourceView } from '../resources/types';
import { Modal } from '../ui';
import { ComposerToolboxMenu, type ComposerToolboxMenuProps } from './ComposerToolboxMenu';

const savedSkill: ResourceView = {
  resource_id: 'res-skill-1',
  version: '2',
  updated_at_ms: 1,
  definition: {
    kind: 'skill',
    name: '已保存文献分析',
    description: '整理实验与引用依据',
    files: [{ path: 'SKILL.md', byte_length: 120 }],
    native_format_verified: true,
  },
};

function renderMenu(overrides: Partial<ComposerToolboxMenuProps> = {}) {
  const onOpen = vi.fn();
  const onPickResource = vi.fn();
  const props: ComposerToolboxMenuProps = {
    slashCommands: {
      resources: [],
      status: 'ready',
      onOpen,
      onRunCommand: vi.fn(),
      onPickResource,
    },
    onOpenResources: vi.fn(),
    ...overrides,
  };
  render(<ComposerToolboxMenu {...props} />);
  fireEvent.click(screen.getByRole('button', { name: '添加内容' }));
  fireEvent.click(screen.getByRole('menuitem', { name: /技能与资源/ }));
  const submenu = screen.getByRole('menu', { name: '技能与资源' });
  return { submenu, props, onOpen, onPickResource };
}

describe('ComposerToolboxMenu skills & MCP submenu', () => {
  it('shows Skills on-demand indicator and self-explanatory MCP loading mode toggle inside 技能与资源', () => {
    const onToggleResourceMode = vi.fn();
    const { submenu, props } = renderMenu({
      resourceMode: 'on_demand',
      onToggleResourceMode,
    });

    const skillsButton = within(submenu).getByRole('button', { name: /技能按需加载/ });
    expect(skillsButton).toHaveClass('ctb-mode-row');
    expect(within(skillsButton).getByText('已开启')).toBeVisible();
    expect(skillsButton).toHaveTextContent('技能按需加载');

    const toggle = within(submenu).getByRole('switch', { name: /MCP 按需加载/ });
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    expect(toggle).toHaveAttribute(
      'title',
      'MCP 按需加载',
    );
    expect(toggle).toHaveTextContent('MCP 按需加载');

    fireEvent.click(toggle);
    expect(onToggleResourceMode).toHaveBeenCalledWith(false);

    fireEvent.click(skillsButton);
    expect(props.onOpenResources).toHaveBeenCalledTimes(1);
  });

  it('renders a static Skills on-demand indicator when onOpenResources is omitted', () => {
    const { submenu } = renderMenu({
      onOpenResources: undefined,
      resourceMode: undefined,
      onToggleResourceMode: undefined,
    });

    const indicator = submenu.querySelector('.ctb-mode-bar .ctb-mode-indicator');
    expect(indicator).not.toBeNull();
    expect(indicator).toHaveTextContent('技能按需加载');
    expect(indicator).toHaveTextContent('已开启');
    expect(indicator).toHaveTextContent('技能按需加载');
    expect(within(submenu).queryByRole('switch')).not.toBeInTheDocument();
  });

  it('shows MCP 按需加载 off when resourceMode is undefined and toggles to true on click', () => {
    const onToggleResourceMode = vi.fn();
    const { submenu } = renderMenu({
      resourceMode: undefined,
      onToggleResourceMode,
    });

    const toggle = within(submenu).getByRole('switch', { name: /MCP 按需加载/ });
    expect(toggle).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(toggle);
    expect(onToggleResourceMode).toHaveBeenCalledWith(true);
  });

  it('shows non-empty builtin and local sections even when saved slashCommands.resources is empty', () => {
    const onPickBuiltinOrLocalResource = vi.fn();
    const { submenu } = renderMenu({
      slashCommands: {
        resources: [],
        status: 'ready',
        onOpen: vi.fn(),
        onRunCommand: vi.fn(),
        onPickResource: vi.fn(),
      },
      builtinSkills: [
        { id: 'builtin-paper', name: '论文审阅助手', description: '检查方法与实验可复现性', category: '科研' },
      ],
      builtinMcps: [
        { id: 'builtin-fetch', name: 'Web Fetch', description: '抓取公开网页内容' },
      ],
      localResources: [
        { local_id: 'local-rg', kind: 'mcp', name: 'Local Search', description: '代码检索', source_label: 'Claude Code' },
      ],
      onPickBuiltinOrLocalResource,
    });

    expect(within(submenu).queryByText(/还没有技能或 MCP/)).not.toBeInTheDocument();
    expect(within(submenu).getByText('内置资源')).toBeVisible();
    expect(within(submenu).getByText('本机已发现')).toBeVisible();
    expect(within(submenu).getByText('内置技能')).toBeVisible();
    expect(within(submenu).getByText('内置 MCP')).toBeVisible();
    expect(within(submenu).getByText('本机 MCP')).toBeVisible();
    expect(within(submenu).getByText(/Claude Code · 代码检索/)).toBeVisible();

    fireEvent.click(within(submenu).getByRole('menuitem', { name: /论文审阅助手/ }));
    expect(onPickBuiltinOrLocalResource).toHaveBeenCalledWith({
      source: 'builtin',
      kind: 'skill',
      id: 'builtin-paper',
      name: '论文审阅助手',
      description: '检查方法与实验可复现性',
    });

    // Zero inline style attributes or <style> tags
    const root = submenu.closest('.ctb-root');
    expect(root?.querySelectorAll('[style]').length).toBe(0);
    expect(root?.querySelectorAll('style').length).toBe(0);
  });

  it('renders all three groups together, filters seamlessly with skillQuery, and picks across groups', () => {
    const onPickBuiltinOrLocalResource = vi.fn();
    const { submenu, onPickResource } = renderMenu({
      slashCommands: {
        resources: [savedSkill],
        status: 'ready',
        onOpen: vi.fn(),
        onRunCommand: vi.fn(),
        onPickResource: vi.fn(),
      },
      builtinSkills: [
        { id: 'builtin-review', name: '实验复核指南', description: '核对指标与基线', category: '实验' },
      ],
      builtinMcps: [
        { id: 'builtin-sqlite', name: 'SQLite MCP', description: '只读查询实验数据库' },
      ],
      localResources: [
        { local_id: 'local-skill-1', kind: 'skill', name: '本机代码规范', description: '代码风格检查', source_label: 'Codex CLI' },
      ],
      onPickBuiltinOrLocalResource,
    });

    expect(within(submenu).getByText('已保存的资源')).toBeVisible();
    expect(within(submenu).getByText('内置资源')).toBeVisible();
    expect(within(submenu).getByText('本机已发现')).toBeVisible();

    const search = within(submenu).getByRole('searchbox', { name: '搜索技能与资源' });
    fireEvent.change(search, { target: { value: '实验' } });

    // Matches savedSkill ("整理实验与引用依据"), builtin-review ("实验复核指南"), builtin-sqlite ("只读查询实验数据库"); excludes local-skill-1
    expect(within(submenu).getByRole('menuitem', { name: /已保存文献分析/ })).toBeVisible();
    expect(within(submenu).getByRole('menuitem', { name: /实验复核指南/ })).toBeVisible();
    expect(within(submenu).getByRole('menuitem', { name: /SQLite MCP/ })).toBeVisible();
    expect(within(submenu).queryByRole('menuitem', { name: /本机代码规范/ })).not.toBeInTheDocument();

    fireEvent.change(search, { target: { value: 'Codex CLI' } });
    expect(within(submenu).getByRole('menuitem', { name: /本机代码规范/ })).toBeVisible();
    expect(within(submenu).queryByRole('menuitem', { name: /已保存文献分析/ })).not.toBeInTheDocument();

    // Enter selects the filtered local item
    fireEvent.keyDown(search, { key: 'Enter' });
    expect(onPickBuiltinOrLocalResource).toHaveBeenCalledWith({
      source: 'local',
      kind: 'skill',
      id: 'local-skill-1',
      name: '本机代码规范',
      description: '代码风格检查',
    });
    expect(onPickResource).not.toHaveBeenCalled();
  });

  it('shows empty state only when saved, builtin, and local sources are all empty', () => {
    const { submenu } = renderMenu({
      slashCommands: {
        resources: [],
        status: 'ready',
        onOpen: vi.fn(),
        onRunCommand: vi.fn(),
        onPickResource: vi.fn(),
      },
      builtinSkills: [],
      builtinMcps: [],
      localResources: [],
    });

    expect(within(submenu).getByText('还没有技能或 MCP')).toBeVisible();
  });

  it('keeps the persistent + trigger as the Escape focus anchor when opening 打开资源库 and other dialogs', async () => {
    const user = userEvent.setup();
    let capturedAnchor: HTMLElement | null = null;
    function Harness() {
      const [modalTitle, setModalTitle] = useState<string | null>(null);
      const [anchor, setAnchor] = useState<HTMLElement | null>(null);
      const openDialog = (title: string) => {
        const active = document.activeElement as HTMLElement | null;
        capturedAnchor = active;
        setAnchor(active);
        setModalTitle(title);
      };
      return (
        <>
          <ComposerToolboxMenu
            slashCommands={{
              resources: [],
              status: 'ready',
              onOpen: vi.fn(),
              onRunCommand: vi.fn(),
              onPickResource: vi.fn(),
            }}
            onOpenResources={() => openDialog('选择资源')}
            onSelectSnippet={vi.fn()}
            onOpenSnippetsManager={() => openDialog('管理模板')}
            onOpenHistory={() => openDialog('输入历史')}
          />
          {modalTitle && (
            <Modal title={modalTitle} anchor={anchor} onClose={() => setModalTitle(null)}>
              <input type="search" data-autofocus aria-label={`${modalTitle}输入`} />
            </Modal>
          )}
        </>
      );
    }

    render(<Harness />);
    const trigger = screen.getByRole('button', { name: '添加内容' });

    await user.click(trigger);
    await user.click(screen.getByRole('menuitem', { name: /技能与资源/ }));
    await user.click(screen.getByRole('button', { name: '打开资源库' }));
    expect(await screen.findByRole('dialog', { name: '选择资源' })).toBeVisible();
    expect(capturedAnchor).toBe(trigger);
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(trigger).toHaveFocus();

    await user.click(trigger);
    await user.click(screen.getByRole('menuitem', { name: /快捷命令/ }));
    await user.click(screen.getByRole('button', { name: '管理模板' }));
    expect(await screen.findByRole('dialog', { name: '管理模板' })).toBeVisible();
    expect(capturedAnchor).toBe(trigger);
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(trigger).toHaveFocus();

    await user.click(trigger);
    await user.click(screen.getByRole('menuitem', { name: /输入历史/ }));
    expect(await screen.findByRole('dialog', { name: '输入历史' })).toBeVisible();
    expect(capturedAnchor).toBe(trigger);
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(trigger).toHaveFocus();
  });
});
