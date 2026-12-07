import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ApiClient } from '../api';
import { instances, project } from '../test/chatFixtures';
import AgentAvatar from './AgentAvatar';
import TeamPanel from './TeamPanel';

const actions = () => ({ onSetup: vi.fn(), onModel: vi.fn(), onSource: vi.fn(), onAuthorization: vi.fn() });

describe('conversation team panel', () => {
  it('shows only this team and routes model/source actions to the exact member', () => {
    const events = actions();
    const roster = [...instances.map(item => ({ ...item, model: item.runtime === 'codex' ? 'configured-model' : null })), { ...instances[0], instance_id: 'unselected', label: '未加入的助手' }];
    render(<TeamPanel project={project({ coordinator: { instance_id: 'claude-one', session_id: null }, executor_ids: ['codex-one'] })} instances={roster} initializing={false} disabled={false} {...events}/>);
    expect(screen.getByRole('heading', { name: '2 位助手' })).toBeVisible();
    expect(screen.queryByText('未加入的助手')).not.toBeInTheDocument();
    expect(screen.getByText('configured-model')).toBeVisible();
    expect(screen.queryByText('执行中')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '修改 分析实例 的模型配置' })); expect(events.onModel).toHaveBeenCalledWith('codex-one');
    fireEvent.click(screen.getByRole('button', { name: '配置 审查实例 的来源' })); expect(events.onSource).toHaveBeenCalledWith('claude-one');
    fireEvent.click(screen.getByRole('button', { name: '配置团队' })); expect(events.onSetup).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '用量设置' })); expect(events.onAuthorization).toHaveBeenCalledOnce();
  });

  it('supports no coordinator, missing member metadata and more than three collaborators', () => {
    const roster = Array.from({ length: 5 }, (_, index) => ({ ...instances[0], instance_id: `member-${index}`, label: `研究助手 ${index}`, runtime: index === 2 ? 'pi' : index === 3 ? 'custom-runtime' : 'codex' }));
    render(<TeamPanel project={project({ executor_ids: [...roster.map(item => item.instance_id), 'missing-private-id'] })} instances={roster} initializing={false} disabled={false} {...actions()}/>);
    expect(screen.getByRole('heading', { name: '6 位助手' })).toBeVisible();
    expect(within(screen.getByRole('region', { name: '当前对话团队' })).getAllByRole('article')).toHaveLength(6);
    expect(screen.getByText('实例信息待载入')).toBeVisible(); expect(screen.queryByText('missing-private-id')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '选择成员' })).toBeEnabled();
  });

  it('does not offer writable controls while disconnected and distinguishes loading from an empty team', () => {
    const props = { project: project(), instances: [], initializing: true, disabled: true, ...actions() };
    const { rerender } = render(<TeamPanel {...props}/>);
    expect(screen.getByRole('heading', { name: '正在载入…' })).toBeVisible(); expect(screen.queryByText('还没有主控')).not.toBeInTheDocument();
    rerender(<TeamPanel {...props} initializing={false}/>);
    for (const button of screen.getAllByRole('button')) expect(button).toBeDisabled();
  });

  it('displays conversation scope badge and triggers onOpenConversationTeam', () => {
    const onOpenConversationTeam = vi.fn();
    const { rerender, container } = render(
      <TeamPanel
        project={project()}
        instances={instances}
        initializing={false}
        disabled={false}
        teamScope="global"
        onOpenConversationTeam={onOpenConversationTeam}
        {...actions()}
      />,
    );
    expect(screen.getByText('沿用全局')).toBeVisible();
    const trigger = screen.getByRole('button', { name: '本对话团队' });
    expect(trigger).toBeEnabled();
    fireEvent.click(trigger);
    expect(onOpenConversationTeam).toHaveBeenCalledOnce();

    rerender(
      <TeamPanel
        project={project()}
        instances={instances}
        initializing={false}
        disabled={false}
        teamScope="custom"
        onOpenConversationTeam={onOpenConversationTeam}
        {...actions()}
      />,
    );
    expect(screen.getByText('本对话自定义')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('fetches scope and opens ConversationTeamDrawer when api prop is provided without external handler', async () => {
    const api = {
      conversationTeamPreferences: vi.fn(async () => ({
        scope: 'custom' as const,
        effective: { mode: 'selected' as const, members: {} },
        global: { mode: 'selected' as const, members: {} },
        override_preferences: { mode: 'selected' as const, members: {} },
      })),
      saveConversationTeamPreferences: vi.fn(),
      agentRuntimes: vi.fn(async () => ({ items: [], diagnostics: [] })),
    } as unknown as ApiClient;

    render(
      <TeamPanel
        project={project()}
        instances={instances}
        initializing={false}
        disabled={false}
        api={api}
        {...actions()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText('本对话自定义')).toBeVisible();
    });

    fireEvent.click(screen.getByRole('button', { name: '本对话团队' }));
    await waitFor(() => {
      expect(screen.getByRole('dialog', { name: '本对话团队' })).toBeVisible();
    });
  });

  it.each(['codex', 'claude', 'pi', 'pi-rpc', 'custom-runtime', undefined])('uses runtime decoration without an availability claim (%s)', runtime => {
    const { container } = render(<AgentAvatar runtime={runtime}/>);
    expect(container.firstElementChild).toHaveAttribute('aria-hidden', 'true');
    expect(container).not.toHaveTextContent(/运行|可用|完成/);
  });
});
