import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { feedDiff } from '../../../test/feedFixtures';
import DiffView, { parseUnifiedDiff } from './DiffView';

describe('unified diff', () => {
  it('classifies lines by prefix and numbers them from the hunk header', () => {
    expect(parseUnifiedDiff(feedDiff.text)).toEqual([
      { kind: 'meta', text: '--- a/crates/prismlab-web/src/feed.rs', oldLine: null, newLine: null },
      { kind: 'meta', text: '+++ b/crates/prismlab-web/src/feed.rs', oldLine: null, newLine: null },
      { kind: 'hunk', text: '@@ -10,4 +10,5 @@ pub fn routes() -> Router {', oldLine: null, newLine: null },
      { kind: 'context', text: '    let limit = query.limit.unwrap_or(200);', oldLine: 10, newLine: 10 },
      { kind: 'del', text: '    if limit > 1000 {', oldLine: 11, newLine: null },
      { kind: 'add', text: '    if limit == 0 || limit > 500 {', oldLine: null, newLine: 11 },
      { kind: 'add', text: '        return Err(invalid_input("limit"));', oldLine: null, newLine: 12 },
      { kind: 'context', text: '    }', oldLine: 12, newLine: 13 },
      { kind: 'meta', text: '\\ No newline at end of file', oldLine: null, newLine: null },
    ]);
  });
  it('treats --- inside a hunk as a deleted line and resets on a new file header', () => {
    const lines = parseUnifiedDiff('@@ -1 +1 @@\n--- removed dashes\ndiff --git a/x b/x\n+loose');
    expect(lines.map(line => line.kind)).toEqual(['hunk', 'del', 'meta', 'add']); expect(lines[3].newLine).toBeNull();
  });
  it('pairs colour with a sign column and can hide context lines', () => {
    const { container } = render(<DiffView text={feedDiff.text} label="feed.rs"/>);
    const added = container.querySelectorAll('.diff-line.add'); expect(added).toHaveLength(2); expect(added[0].querySelector('.diff-sign')).toHaveTextContent('+');
    expect(container.querySelector('.diff-line.del .diff-sign')).toHaveTextContent('-'); expect(container.querySelectorAll('.diff-line.context')).toHaveLength(2);
    const toggle = screen.getByRole('button', { name: '仅看变更行' }); expect(toggle).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(toggle); expect(container.querySelectorAll('.diff-line.context')).toHaveLength(0);
    expect(screen.getByRole('button', { name: '显示上下文' })).toHaveAttribute('aria-pressed', 'true'); expect(container.querySelector('[style]')).toBeNull();
  });
  it('starts with changed lines only on narrow screens', () => {
    vi.spyOn(window, 'matchMedia').mockImplementation(query => ({ media: query, matches: true, onchange: null, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => true }));
    const { container } = render(<DiffView text={feedDiff.text} label="feed.rs"/>);
    expect(container.querySelectorAll('.diff-line.context')).toHaveLength(0);
  });
  it('marks truncation and empty diffs', () => {
    const { rerender } = render(<DiffView text="+only" truncated label="a"/>);
    expect(screen.getByText('差异超过展示上限，已截断')).toBeVisible();
    expect(screen.queryByRole('button', { name: /仅看变更行|显示上下文/ })).not.toBeInTheDocument();
    expect(screen.getByRole('group', { name: '差异视图模式' })).toBeVisible();
    rerender(<DiffView text="" label="a"/>);
    expect(screen.getByText('差异为空')).toBeVisible();
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });
});
