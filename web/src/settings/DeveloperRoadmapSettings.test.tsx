import { fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { agentConfigBackend } from '../test/agentConfigFixtures';
import { searchSettings } from './catalog';
import ChannelSettings from './ChannelSettings';
import { getAppPreferences, updateAppPreferences } from './preferences';

afterEach(() => {
  updateAppPreferences({ developerMode: false });
  window.localStorage.clear();
  vi.unstubAllGlobals();
});

function setupSettings() {
  const backend = agentConfigBackend();
  vi.stubGlobal('fetch', backend.transport);
  return render(<ChannelSettings token="key" connected />);
}

describe('hidden developer mode and roadmap progress view', () => {
  it('hides developer roadmap tabs and search entries by default for release users', async () => {
    setupSettings();
    expect(await screen.findByRole('tab', { name: '关于与更新' })).toBeVisible();
    expect(screen.queryByRole('tab', { name: '开发进度总览' })).not.toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: '用量与额度' })).not.toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: '多语言（i18n）' })).not.toBeInTheDocument();
    expect(searchSettings('i18n', undefined, false)).toHaveLength(0);
    expect(searchSettings('i18n', undefined, true).some(item => item.tab === 'dev-i18n')).toBe(true);
  });

  it('unlocks developer mode after 5 taps in About & Updates, shows live vs planned status, and cleanly turns off', async () => {
    const { container } = setupSettings();
    fireEvent.click(await screen.findByRole('tab', { name: '关于与更新' }));

    const trigger = screen.getByRole('button', { name: 'PrismLab 架构与版本标识' });
    for (let i = 0; i < 4; i += 1) {
      fireEvent.click(trigger);
    }
    expect(getAppPreferences().developerMode).toBe(false);
    expect(screen.queryByRole('tab', { name: '开发进度总览' })).not.toBeInTheDocument();

    fireEvent.click(trigger);
    expect(getAppPreferences().developerMode).toBe(true);
    expect(screen.getByRole('switch', { name: '开发者模式' })).toHaveAttribute('aria-checked', 'true');

    const roadmapTab = screen.getByRole('tab', { name: '开发进度总览' });
    expect(roadmapTab).toBeVisible();
    expect(screen.getByRole('tab', { name: '多语言（i18n）' })).toBeVisible();
    fireEvent.click(roadmapTab);

    expect(screen.getByRole('heading', { name: '开发进度总览' })).toBeVisible();
    const filters = screen.getByRole('group', { name: '按实现状态筛选' });
    fireEvent.click(within(filters).getByRole('button', { name: '规划中' }));
    expect(screen.getByText('多语言国际化（i18n）')).toBeVisible();
    expect(screen.queryByText('常规与桌面窗口')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: '网络与代理' }));
    expect(screen.getByRole('heading', { name: '网络与代理' })).toBeVisible();
    expect(screen.getByText(/已实装（现已可用/)).toBeVisible();
    expect(screen.getByText(/待实现（规划中/)).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();

    // Disabling developer mode from the roadmap tab returns cleanly to About & hides dev tabs.
    fireEvent.click(screen.getByRole('tab', { name: '开发进度总览' }));
    fireEvent.click(screen.getByRole('button', { name: '退出开发视图' }));
    expect(getAppPreferences().developerMode).toBe(false);
    expect(screen.queryByRole('tab', { name: '开发进度总览' })).not.toBeInTheDocument();
    expect(screen.getByRole('tab', { name: '关于与更新' })).toHaveAttribute('aria-selected', 'true');
  });
});
