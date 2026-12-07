import { describe, expect, it } from 'vitest';
import { shortenPath, splitPathTail } from './paths';

const LONG = 'D:\\project\\prismlab\\.workflow\\implementation\\UX-2026-11-05-reference-apps\\baseline\\fixture-wf\\runtime-20261105-230156\\workflows-ui-20261102';

describe('middle-elided project paths', () => {
  it('keeps short paths unchanged and strips only the extended-length prefix', () => {
    expect(shortenPath('D:\\work\\new-lab')).toBe('D:\\work\\new-lab');
    expect(shortenPath('\\\\?\\D:\\work\\new-lab')).toBe('D:\\work\\new-lab');
    expect(shortenPath('/home/user/research')).toBe('/home/user/research');
  });
  it('keeps the drive, first folder and the last two folders of a long Windows path', () => {
    expect(shortenPath(LONG, 64)).toBe('D:\\project\\…\\runtime-20261105-230156\\workflows-ui-20261102');
    expect(shortenPath(LONG, 48)).toBe('D:\\project\\…\\workflows-ui-20261102');
    expect(shortenPath(LONG, 40)).toBe('D:\\project\\…\\workflows-ui-20261102');
    expect(shortenPath(`\\\\?\\${LONG}`, 48)).toBe('D:\\project\\…\\workflows-ui-20261102');
  });
  it('falls back to the leaf alone, then clips the leaf in the middle, never dropping the drive', () => {
    expect(shortenPath(LONG, 30)).toBe('D:\\…\\workflows-ui-20261102');
    const clipped = shortenPath(LONG, 16);
    expect(clipped.startsWith('D:\\…\\')).toBe(true); expect(clipped).toContain('…'); expect(clipped.length).toBeLessThanOrEqual(16); expect(clipped.endsWith('1102')).toBe(true);
  });
  it('handles POSIX, UNC and relative paths and non-Latin names', () => {
    expect(shortenPath('/home/user/projects/2026/experiments/检索研究-第二轮', 32)).toBe('/home/…/experiments/检索研究-第二轮');
    expect(shortenPath('\\\\lab-server\\share\\groups\\vision\\runs\\2026-11\\final', 41)).toBe('\\\\lab-server\\share\\groups\\…\\2026-11\\final');
    expect(shortenPath('\\\\lab-server\\share\\groups\\vision\\runs\\2026-11\\final', 40)).toBe('\\\\lab-server\\share\\groups\\…\\final');
    expect(shortenPath('projects/archive/2025/very-long-directory-name/leaf', 30)).toBe('projects/…/leaf');
  });
  it('splits the last folder off so the head can be clipped by layout', () => {
    expect(splitPathTail('D:\\research\\search')).toEqual({ head: 'D:\\research\\', tail: 'search' });
    expect(splitPathTail('/home/user/lab/')).toEqual({ head: '/home/user/', tail: 'lab/' });
    expect(splitPathTail('workspace')).toEqual({ head: '', tail: 'workspace' });
    expect(splitPathTail('\\\\?\\D:\\x\\y')).toEqual({ head: 'D:\\x\\', tail: 'y' });
  });
});
