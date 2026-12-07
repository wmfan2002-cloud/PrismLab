import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { Button } from './button';
import { cn } from '../../lib/utils';

describe('shadcn button', () => {
  it('preserves native click and disabled semantics and lets caller utilities win', () => {
    const click = vi.fn(); const view = render(<Button onClick={click} className="px-7">运行</Button>);
    const button = screen.getByRole('button', { name: '运行' });
    expect(button).toHaveAttribute('data-slot', 'button'); expect(button).toHaveClass('px-7'); expect(button).not.toHaveClass('px-4');
    fireEvent.click(button); expect(click).toHaveBeenCalledOnce();
    view.rerender(<Button disabled onClick={click}>运行</Button>); fireEvent.click(button); expect(click).toHaveBeenCalledOnce();
    expect(cn('p-2', false && 'hidden', ['px-3'], { 'text-sm': true }, 'p-4')).toBe('text-sm p-4');
  });
  it('supports a semantic child without adding another interactive element', () => {
    render(<Button asChild variant="outline" size="sm"><a href="#materials">查看资料</a></Button>);
    expect(screen.getByRole('link', { name: '查看资料' })).toHaveClass('border-border', 'bg-raised', 'min-h-[var(--control-height-sm)]');
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });
});
