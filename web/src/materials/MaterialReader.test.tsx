import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import MaterialReader from './MaterialReader';

describe('continuous material reading workspace', () => {
  it('switches compact reading views without unmounting the document or resetting its reading position', () => {
    render(<MaterialReader toolbar={<button>固定此版本</button>} context={<p>计划 v2 使用了取样记录 v1。</p>}><p>这份已保存的正文保持不变。</p></MaterialReader>);
    const document = screen.getByRole('article', { name: '资料正文' }); document.scrollTop = 360;
    fireEvent.click(screen.getByRole('button', { name: '版本与来源' }));
    expect(screen.getByRole('button', { name: '版本与来源' })).toHaveAttribute('aria-pressed', 'true');
    expect(document.closest('.material-reader')).toHaveClass('is-reading-context');
    expect(screen.getByRole('complementary', { name: '版本与来源' })).toHaveTextContent('计划 v2 使用了取样记录 v1。');
    expect(screen.getByRole('button', { name: '固定此版本' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '正文' }));
    expect(screen.getByRole('article', { name: '资料正文' })).toBe(document); expect(document.scrollTop).toBe(360);
    expect(document.closest('.material-reader')).toHaveClass('is-reading-content');
    expect(screen.getByRole('button', { name: '正文' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('names publication context separately without implying it is the local version history', () => {
    render(<MaterialReader contextLabel="发布来源" context={<p>来自证据整理 · 源版本 v4</p>}><p>发布的不可变内容。</p></MaterialReader>);
    fireEvent.click(screen.getByRole('button', { name: '发布来源' }));
    expect(screen.getByRole('complementary', { name: '发布来源' })).toHaveTextContent('源版本 v4');
    expect(screen.queryByRole('button', { name: '版本与来源' })).not.toBeInTheDocument();
  });
});
