import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { ApiClient, saveToken } from './api';
import { chatBackend } from './test/chatFixtures';

afterEach(() => vi.useRealTimers());

describe('native-ended state in the complete workbench', () => {
  it('stops reconnect guidance and polling immediately, preserving the actual chat draft', async () => {
    vi.spyOn(ApiClient.prototype, 'service').mockResolvedValue({ service_id: 'isolated-native-boot', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    const { state, transport } = chatBackend(); saveToken('key'); render(<App/>);
    await screen.findByRole('button', { name: '对话工具' });
    const input = await screen.findByRole('textbox', { name: '发送给主控的消息' });
    fireEvent.change(input, { target: { value: '后台结束后继续保留我的草稿' } });
    state.failProject = true; fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.getByText(/读取最新状态失败/)).toBeVisible());
    expect(screen.getByText('本地服务连接中断；恢复连接后再提交决定。')).toBeVisible();
    input.focus();
    await act(async () => { window.__PRISMLAB_DESKTOP_EXIT__!.serviceEnded({ version: 1, serviceId: 'isolated-native-boot' }); });
    expect(screen.getByText('后台已结束')).toBeVisible(); expect(input).toHaveValue('后台结束后继续保留我的草稿'); expect(input).toHaveFocus();
    expect(screen.queryByText(/读取最新状态失败/)).not.toBeInTheDocument(); expect(screen.queryByText('本地服务连接中断；恢复连接后再提交决定。')).not.toBeInTheDocument();
    expect(screen.getByText('后台已结束，草稿保留。')).toBeVisible(); expect(screen.queryByRole('button', { name: '重新读取' })).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '发送消息' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '收起提示' })); expect(screen.queryByText(/本地服务已经结束。草稿和当前页面/)).not.toBeInTheDocument(); expect(screen.getByText('后台已结束')).toBeVisible();
    vi.useFakeTimers(); const calls = transport.mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(10000); fireEvent(window, new Event('focus')); });
    expect(transport).toHaveBeenCalledTimes(calls);
    expect(transport.mock.calls.some(([path, init]) => /\/(shutdown|messages)$/.test(String(path)) && init?.method === 'POST')).toBe(false);
  });
});
