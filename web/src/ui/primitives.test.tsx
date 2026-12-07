import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { Save } from 'lucide-react';
import { Button, Callout, EmptyState, ErrorState, Field, IconButton, InlineLoading, Modal, ModalFooter, Notice, Skeleton, StatusChip, Tag, TextButton } from '.';

describe('shared UI primitives', () => {
  it('renders the one button style with variants, sizes, a default non-submit type and a busy state', () => {
    const click = vi.fn();
    const { rerender } = render(<form onSubmit={event => { event.preventDefault(); throw new Error('should not submit'); }}><Button icon={<Save size={14}/>} onClick={click}>保存</Button></form>);
    const button = screen.getByRole('button', { name: '保存' });
    expect(button).toHaveClass('button', 'secondary'); expect(button).toHaveAttribute('type', 'button'); expect(button).not.toHaveAttribute('aria-busy');
    fireEvent.click(button); expect(click).toHaveBeenCalledTimes(1);
    rerender(<Button variant="primary" size="sm" busy type="submit">提交</Button>);
    const busy = screen.getByRole('button', { name: '提交' }); expect(busy).toHaveClass('primary', 'small'); expect(busy).toHaveAttribute('aria-busy', 'true'); expect(busy).toHaveAttribute('type', 'submit'); expect(busy.querySelector('.spin')).not.toBeNull();
    rerender(<Button variant="danger-quiet">停止</Button>); expect(screen.getByRole('button', { name: '停止' })).toHaveClass('quiet', 'danger-text');
  });
  it('keeps icon names and disabled behavior without duplicate native title tooltips', () => {
    const click = vi.fn(); render(<><IconButton label="关闭提示" icon={<Save/>} onClick={click}/><IconButton label="刷新" title="刷新工作区" icon={<Save/>} disabled/><TextButton onClick={click}>查看</TextButton></>);
    const close = screen.getByRole('button', { name: '关闭提示' }); expect(close).not.toHaveAttribute('title'); expect(close).toHaveClass('icon-button'); fireEvent.click(close);
    expect(screen.getByRole('button', { name: '刷新' })).not.toHaveAttribute('title'); expect(screen.getByRole('button', { name: '刷新' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '查看' })); expect(click).toHaveBeenCalledTimes(2); expect(screen.getByRole('button', { name: '查看' })).toHaveClass('text-button');
  });
  it('shows notices by tone with an optional title and role, and callouts with trailing actions', () => {
    const { container, rerender } = render(<Notice tone="error" role="alert" title="操作未完成"><p>原因</p></Notice>);
    expect(screen.getByRole('alert')).toHaveClass('notice', 'error'); expect(screen.getByText('操作未完成').tagName).toBe('STRONG'); expect(container.querySelector('svg')).not.toBeNull();
    rerender(<Notice tone="warning" icon={false} compact>只读提示</Notice>); expect(screen.getByText('只读提示').parentElement).toHaveClass('notice', 'warning', 'compact'); expect(container.querySelector('svg')).toBeNull();
    rerender(<Callout tone="warning" label="主控会话恢复" actions={<button>查看</button>}>待核对</Callout>);
    expect(screen.getByRole('region', { name: '主控会话恢复' })).toHaveClass('callout', 'warning'); expect(screen.getByText('待核对')).toHaveClass('callout-text'); expect(screen.getByRole('button', { name: '查看' }).parentElement).toHaveClass('callout-actions');
    rerender(<Callout role="status">读取失败</Callout>); expect(screen.getByRole('status')).toHaveClass('callout', 'info'); expect(screen.queryByRole('region')).not.toBeInTheDocument();
  });
  it('labels a field by its text and hint, and renders chips, tags and empty or loading states', () => {
    render(<><Field label="模型" hint="可留空"><input/></Field><StatusChip tone="teal" dot>执行中</StatusChip><Tag tone="available">已接入</Tag><Tag>草稿</Tag>
      <EmptyState title="还没有记录" action={<button>新建</button>}>说明文字</EmptyState><EmptyState headingLevel={2} compact title="空列表"/><InlineLoading>正在读取…</InlineLoading></>);
    expect(screen.getByLabelText(/^模型/)).toBeInstanceOf(HTMLInputElement); expect(screen.getByText('可留空')).toHaveClass('field-hint');
    expect(screen.getByText('执行中')).toHaveClass('status-badge', 'teal'); expect(screen.getByText('执行中').querySelector('span')).not.toBeNull();
    expect(screen.getByText('已接入')).toHaveClass('subtle-label', 'available'); expect(screen.getByText('草稿')).toHaveClass('subtle-label');
    expect(screen.getByRole('heading', { level: 3, name: '还没有记录' })).toBeVisible(); expect(screen.getByText('说明文字')).toBeVisible(); expect(screen.getByRole('heading', { level: 2, name: '空列表' }).parentElement).toHaveClass('empty-state', 'compact');
    expect(screen.getByRole('status')).toHaveTextContent('正在读取…');
  });
  it('puts dialog actions in a footer with an optional context line', () => {
    render(<Modal title="确认" onClose={vi.fn()} className="custom"><ModalFooter context="不会启动 Agent"><button>确定</button></ModalFooter></Modal>);
    expect(screen.getByRole('dialog', { name: '确认' })).toHaveClass('modal', 'custom'); expect(screen.getByText('不会启动 Agent')).toHaveClass('footer-context');
    expect(screen.getByRole('button', { name: '确定' }).parentElement).toHaveClass('modal-footer');
  });
  it('tiles the empty-state icon, announces load errors and skeletons, and sizes icon buttons', () => {
    const { container } = render(<><EmptyState icon={<Save/>} title="没有资料"/><ErrorState title="读取失败" action={<button>重试</button>}>服务暂不可用</ErrorState>
      <Skeleton label="正在读取任务" lines={2}/><IconButton label="筛选" size="sm" aria-pressed icon={<Save/>}/></>);
    expect(container.querySelector('.empty-state-icon > svg')).not.toBeNull(); expect(container.querySelector('.empty-state-icon')).toHaveAttribute('aria-hidden', 'true');
    expect(screen.getByRole('alert')).toHaveClass('empty-state', 'error'); expect(within(screen.getByRole('alert')).getByRole('heading', { level: 3, name: '读取失败' })).toBeVisible();
    expect(within(screen.getByRole('alert')).getByRole('button', { name: '重试' })).toBeVisible();
    expect(screen.getByRole('status')).toHaveTextContent('正在读取任务'); expect(screen.getByRole('status').querySelectorAll('span[aria-hidden]')).toHaveLength(2);
    expect(screen.getByRole('button', { name: '筛选' })).toHaveClass('icon-button', 'small'); expect(screen.getByRole('button', { name: '筛选' })).toHaveAttribute('aria-pressed', 'true');
  });
});
