/**
 * Deterministic workspace monograms, palette hues, and shared localStorage helpers
 * for pinned / recent projects (kept in sync with App.tsx and ProjectSwitcher.tsx).
 */

export const PINNED_PROJECTS_KEY = 'prismlab:pinned-projects';
export const RECENT_PROJECTS_KEY = 'prismlab:recent-projects';

export type ProjectHue = 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7;

const CJK_START = /^[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u;
const LEADING_NON_WORD = /^[^\p{L}\p{N}]+/u;
const ASCII_ALNUM = /^[A-Za-z0-9]/;

/**
 * Deterministic FNV-1a 32-bit hash mapped to 8 muted slate-harmonized hues (0..7).
 * Mapped purely via `data-project-hue` in CSS (strict CSP: zero inline styles).
 */
export function projectHue(seed: string): ProjectHue {
  const normalized = seed.trim() || 'prismlab';
  let hash = 2166136261;
  for (let index = 0; index < normalized.length; index += 1) {
    hash ^= normalized.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return ((hash >>> 0) % 8) as ProjectHue;
}

/**
 * Produces a crisp 1–2 character monogram for a workspace name:
 * - CJK names use the leading character (`检索研究` → `检`).
 * - Multi-word / kebab / snake names use initials (`my-app` → `MA`, `code_review` → `CR`).
 * - camelCase / PascalCase names use segment initials (`PrismLab` → `PL`, `myApp` → `MA`).
 * - Flat single words use their first 2 uppercase characters (`research` → `RE`).
 */
export function projectMonogram(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) return 'P';

  const cleaned = trimmed.replace(LEADING_NON_WORD, '') || trimmed;
  if (CJK_START.test(cleaned)) {
    return Array.from(cleaned)[0] ?? 'P';
  }

  const words = cleaned.split(/[\s\-_./\\]+/).filter(Boolean);
  if (words.length >= 2) {
    const first = words[0];
    const second = words[1];
    if (ASCII_ALNUM.test(first) && ASCII_ALNUM.test(second)) {
      return `${first[0]}${second[0]}`.toUpperCase();
    }
    const lead = Array.from(first)[0] ?? '';
    const next = Array.from(second)[0] ?? '';
    return `${lead}${next}`.toLocaleUpperCase() || 'P';
  }

  const word = words[0] ?? cleaned;
  const camelParts = word.match(/[A-Z]+(?=[A-Z][a-z]|\d|$)|[A-Z]?[a-z]+|\d+/g);
  if (camelParts && camelParts.length >= 2) {
    return `${camelParts[0][0]}${camelParts[1][0]}`.toUpperCase();
  }

  const chars = Array.from(word);
  if (chars.length >= 2) {
    return `${chars[0]}${chars[1]}`.toLocaleUpperCase();
  }
  return (chars[0] ?? 'P').toLocaleUpperCase();
}

function readStoredIdList(key: string): string[] {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return [];
    const parsed: unknown = JSON.parse(window.localStorage.getItem(key) ?? '[]');
    if (Array.isArray(parsed)) {
      return [...new Set(parsed.filter((item): item is string => typeof item === 'string' && item.length > 0))];
    }
  } catch {
    /* ignore storage errors */
  }
  return [];
}

function writeStoredIdList(key: string, ids: string[]): void {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return;
    window.localStorage.setItem(key, JSON.stringify(ids));
  } catch {
    /* ignore storage errors */
  }
}

/** Reads pinned project IDs from the shared `prismlab:pinned-projects` key. */
export function readPinnedProjectIds(): string[] {
  return readStoredIdList(PINNED_PROJECTS_KEY);
}

/** Toggles a project ID in `prismlab:pinned-projects` and returns the updated list. */
export function togglePinnedProjectId(projectId: string): string[] {
  const previous = readPinnedProjectIds();
  const next = previous.includes(projectId)
    ? previous.filter(id => id !== projectId)
    : [projectId, ...previous];
  writeStoredIdList(PINNED_PROJECTS_KEY, next);
  return next;
}

/** Reads recently opened project IDs (MRU order) from `prismlab:recent-projects`. */
export function readRecentProjectIds(): string[] {
  return readStoredIdList(RECENT_PROJECTS_KEY);
}
