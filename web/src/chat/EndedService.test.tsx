import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { LabLifecycleScope, LabRetainedNotice } from '../LabLifecycle';
import { useLabActivity, useLabServiceEnded, useLabWork } from '../labActivity';
import { ConnectionState } from '../shell/Connection';
import ChatNotices from './ChatNotices';
import ChatComposer from './ChatComposer';
import { project } from '../test/chatFixtures';
import { useState } from 'react';

function RetainedConversation() {
  const active = useLabActivity(); const serviceEnded = useLabServiceEnded(); const [draft, setDraft] = useState('原来的草稿');
  useLabWork('草稿', 'draft', !!draft);
  useLabWork('待核对的发送请求', 'uncertain', true);
  return <>
    <ConnectionState connection="disconnected" active={active}/>
    <LabRetainedNotice/>
    <ChatNotices project={project()} initializing={false} connected={false} locked={false} refreshError="请检查启动终端" onRetryRefresh={vi.fn()} onRetryFeed={vi.fn()} onStart={vi.fn()} onProfile={vi.fn()} onAuthorize={vi.fn()}/>
    <ChatComposer value={draft} onChange={setDraft} onSend={vi.fn()} onStop={vi.fn()} canSend={false} canStop={false} disabledReason={serviceEnded ? '后台已结束，草稿保留。' : '连接中断，重连后继续。'} error="发送结果未知，请核对原请求"/>
  </>;
}

describe('retained conversation after confirmed native service end', () => {
  it('keeps drafts and unknown writes while removing stale read-retry guidance', async () => {
    render(<LabLifecycleScope api={new ApiClient('key')}><RetainedConversation/></LabLifecycleScope>);
    expect(screen.getByText('连接中断')).toBeVisible(); expect(screen.getByText(/读取最新状态失败/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看详情' })); expect(screen.getByText(/请检查启动终端/)).toBeVisible();
    await act(async () => { window.__PRISMLAB_DESKTOP_EXIT__!.request({ version: 1, requestId: 'f'.repeat(32), serviceId: 'boot-one', ownership: 'attached', serviceEnded: true }); });
    expect(screen.getByRole('button', { name: '关闭窗口' })).toBeDisabled();
    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.getByText('后台已结束')).toBeVisible();
    expect(screen.queryByText(/请检查启动终端/)).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '重新读取' })).not.toBeInTheDocument();
    expect(screen.getByRole('textbox', { name: '发送给主控的消息' })).toHaveValue('原来的草稿');
    expect(screen.getByText('后台已结束，草稿保留。')).toBeVisible(); expect(screen.getByRole('alert')).toHaveTextContent('发送结果未知，请核对原请求');
  });
  it('updates a visible conversation when the native backend ends without opening a close dialog', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'service').mockResolvedValue({ service_id: 'boot-one', version: '1', phase: 'running', projects: [], shutdown: null, last_shutdown: null });
    await act(async () => { render(<LabLifecycleScope api={api} checkOnStart><RetainedConversation/></LabLifecycleScope>); });
    const field = screen.getByRole('textbox', { name: '发送给主控的消息' }); field.focus();
    await act(async () => { window.__PRISMLAB_DESKTOP_EXIT__!.serviceEnded({ version: 1, serviceId: 'boot-one' }); });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(field).toHaveFocus(); expect(field).toHaveValue('原来的草稿');
    expect(screen.getByText('后台已结束')).toBeVisible(); expect(screen.queryByText(/请检查启动终端/)).not.toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('发送结果未知');
    expect(screen.getByText(/本地服务已经结束。草稿和当前页面保留/)).toBeVisible();
    expect(screen.queryByRole('button', { name: '收起提示' })).not.toBeInTheDocument();
    expect(window.__PRISMLAB_DESKTOP_EXIT__!.status('f'.repeat(32)).disposition).toBe('unavailable');
  });
});
