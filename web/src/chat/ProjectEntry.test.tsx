import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ProjectEntry from './ProjectEntry';
import { ApiError } from '../api';
import { currentPlatform } from '../settings/labels';

afterEach(() => { vi.restoreAllMocks(); });

describe('explicit directory actions', () => {
  it('shows real project names, paths and states, and searches without opening anything', () => {
    const open = vi.fn(); const register = vi.fn();
    render(<ProjectEntry projects={[{ id: 'one', name: '检索研究', directory: 'D:/research/search', statusLabel: '已暂停' }, { id: 'two', name: '模型评估', directory: 'D:/research/evaluation', statusLabel: '有执行中的工作' }]} onOpen={open} onRegister={register} onCreate={vi.fn()}/>);
    expect(screen.getByRole('heading', { name: '项目', level: 1 })).toBeVisible();
    expect(screen.getByText('2 个项目')).toBeVisible();
    expect(screen.getByRole('button', { name: /检索研究/ })).toHaveTextContent('已暂停');
    fireEvent.change(screen.getByRole('textbox', { name: '搜索项目' }), { target: { value: 'evaluation' } });
    expect(screen.queryByRole('button', { name: /检索研究/ })).not.toBeInTheDocument();
    const evaluation = screen.getByRole('button', { name: /模型评估/ }); expect(evaluation).toHaveTextContent('有执行中的工作');
    expect(open).not.toHaveBeenCalled(); expect(register).not.toHaveBeenCalled();
    fireEvent.click(evaluation); expect(open).toHaveBeenCalledWith('two');
    fireEvent.change(screen.getByRole('textbox', { name: '搜索项目' }), { target: { value: 'missing' } });
    expect(screen.getByRole('status')).toHaveTextContent('没有匹配的项目');
  });
  it('leaves the project list readable but blocks opening when the outcome is locked', () => {
    const open = vi.fn(); render(<ProjectEntry projects={[{ id: 'one', name: '待核对研究', directory: 'D:/research', statusLabel: '待核对' }]} onOpen={open} onRegister={vi.fn()} locked/>);
    expect(screen.getByRole('button', { name: /待核对研究/ })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: /待核对研究/ })); expect(open).not.toHaveBeenCalled();
  });
  it('preserves a supplied workspace conflict reason and leaves directory choices available', () => {
    const message = '此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。';
    const failure = new ApiError('project_workspace_conflict', message, 409);
    const open = vi.fn(); const register = vi.fn(); const create = vi.fn();
    const props = { projects: [], onOpen: open, onRegister: register, onCreate: create };
    const view = render(<ProjectEntry {...props}/>);
    fireEvent.change(screen.getByLabelText('已有目录路径'), { target: { value: 'D:\\work\\copied-project' } });
    view.rerender(<ProjectEntry {...props} error={failure.message}/>);
    expect(screen.getByRole('alert')).toHaveTextContent(message);
    expect(screen.getByLabelText('已有目录路径')).toHaveValue('D:\\work\\copied-project');
    expect(screen.queryByRole('button', { name: '重试原请求' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('radio', { name: '新建目录' }));
    expect(screen.getByLabelText('父目录路径')).toBeEnabled();
    expect(open).not.toHaveBeenCalled(); expect(register).not.toHaveBeenCalled(); expect(create).not.toHaveBeenCalled();
  });
  it('defaults to opening an existing directory and only creates on the separate explicit action', () => {
    const open = vi.fn(); const register = vi.fn(); const create = vi.fn(); render(<ProjectEntry projects={[]} onOpen={open} onRegister={register} onCreate={create}/>);
    expect(screen.getByRole('radio', { name: '打开已有目录' })).toBeChecked(); expect(screen.getByRole('button', { name: '打开项目' })).toBeDisabled(); expect(register).not.toHaveBeenCalled(); expect(create).not.toHaveBeenCalled();
    const isWindows = currentPlatform() === 'windows';
    expect(screen.getByLabelText('已有目录路径')).toHaveAttribute('placeholder', isWindows ? '例如 D:/projects/my-research' : '例如 ~/projects/my-research');
    fireEvent.change(screen.getByLabelText('已有目录路径'), { target: { value: ' D:\\existing-project ' } }); fireEvent.click(screen.getByRole('button', { name: '打开项目' })); expect(register).toHaveBeenCalledWith('D:\\existing-project'); expect(create).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('radio', { name: '新建目录' })); expect(screen.getByLabelText('父目录路径')).toHaveValue(''); expect(screen.getByRole('button', { name: '创建并进入项目' })).toBeDisabled(); fireEvent.change(screen.getByLabelText('父目录路径'), { target: { value: ' D:\\projects ' } }); fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: ' new-project ' } }); fireEvent.click(screen.getByRole('button', { name: '创建并进入项目' }));
    expect(create).toHaveBeenCalledWith({ parent: 'D:\\projects', directory_name: 'new-project', name: 'new-project' }); expect(open).not.toHaveBeenCalled(); expect(register).toHaveBeenCalledTimes(1);
    expect(screen.getByLabelText('父目录路径')).toHaveAttribute('placeholder', isWindows ? '例如 D:/projects' : '例如 ~/projects');
  });
  it('preserves a separate path draft for each action without interpreting a mode switch as a filesystem request', () => {
    const register = vi.fn(); const create = vi.fn(); render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={register} onCreate={create}/>);
    fireEvent.change(screen.getByLabelText('已有目录路径'), { target: { value: '/home/user/existing' } }); fireEvent.click(screen.getByRole('radio', { name: '新建目录' })); fireEvent.change(screen.getByLabelText('父目录路径'), { target: { value: '/home/user' } }); fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: 'new-project' } });
    fireEvent.click(screen.getByRole('radio', { name: '打开已有目录' })); expect(screen.getByLabelText('已有目录路径')).toHaveValue('/home/user/existing'); fireEvent.click(screen.getByRole('radio', { name: '新建目录' })); expect(screen.getByLabelText('父目录路径')).toHaveValue('/home/user'); expect(screen.getByLabelText('新目录名称')).toHaveValue('new-project'); expect(register).not.toHaveBeenCalled(); expect(create).not.toHaveBeenCalled();
  });
  it('locks the exact creation intent after an unknown result and keeps the original retry reachable', () => {
    const create = vi.fn(); const retry = vi.fn(); const props = { projects: [], onOpen: vi.fn(), onRegister: vi.fn(), onCreate: create };
    const view = render(<ProjectEntry {...props}/>); fireEvent.click(screen.getByRole('radio', { name: '新建目录' })); fireEvent.change(screen.getByLabelText('父目录路径'), { target: { value: 'D:\\projects' } });
    view.rerender(<ProjectEntry {...props} locked error="目录创建结果尚未确认" onRetry={retry}/>); expect(screen.getByRole('radio', { name: '打开已有目录' })).toBeDisabled(); expect(screen.getByLabelText('父目录路径')).toHaveValue('D:\\projects'); expect(screen.getByLabelText('父目录路径')).toBeDisabled(); expect(screen.getByRole('button', { name: '创建并进入项目' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); expect(retry).toHaveBeenCalledTimes(1); expect(create).not.toHaveBeenCalled();
  });
  it('rejects null characters without making directory existence or platform assumptions', () => {
    const create = vi.fn(); render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={vi.fn()} onCreate={create}/>); fireEvent.click(screen.getByRole('radio', { name: '新建目录' })); fireEvent.change(screen.getByLabelText('父目录路径'), { target: { value: 'D:\\bad\0path' } }); fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: '新研究' } }); fireEvent.click(screen.getByRole('button', { name: '创建并进入项目' })); expect(screen.getByRole('alert')).toHaveTextContent('目录路径不能包含空字符'); expect(create).not.toHaveBeenCalled();
    fireEvent.change(screen.getByLabelText('父目录路径'), { target: { value: '/home/user' } }); expect(screen.queryByRole('alert')).not.toBeInTheDocument(); fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: '../new' } }); fireEvent.click(screen.getByRole('button', { name: '创建并进入项目' })); expect(screen.getByRole('alert')).toHaveTextContent('只能是一层名称'); fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: '新研究' } }); fireEvent.click(screen.getByRole('button', { name: '创建并进入项目' })); expect(create).toHaveBeenCalledWith({ parent: '/home/user', directory_name: '新研究', name: '新研究' });
  });

  it('uses platform-appropriate example placeholders for Windows and POSIX platforms', () => {
    vi.spyOn(navigator, 'platform', 'get').mockReturnValue('');
    const ua = vi.spyOn(navigator, 'userAgent', 'get');

    ua.mockReturnValue('Mozilla/5.0 (X11; Linux x86_64)');
    const linuxView = render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={vi.fn()} onCreate={vi.fn()}/>);
    expect(screen.getByLabelText('已有目录路径')).toHaveAttribute('placeholder', '例如 ~/projects/my-research');
    fireEvent.click(screen.getByRole('radio', { name: '新建目录' }));
    expect(screen.getByLabelText('父目录路径')).toHaveAttribute('placeholder', '例如 ~/projects');
    linuxView.unmount();

    ua.mockReturnValue('Mozilla/5.0 (Windows NT 10.0; Win64; x64)');
    render(<ProjectEntry projects={[]} onOpen={vi.fn()} onRegister={vi.fn()} onCreate={vi.fn()}/>);
    expect(screen.getByLabelText('已有目录路径')).toHaveAttribute('placeholder', '例如 D:/projects/my-research');
    fireEvent.click(screen.getByRole('radio', { name: '新建目录' }));
    expect(screen.getByLabelText('父目录路径')).toHaveAttribute('placeholder', '例如 D:/projects');
  });
});
