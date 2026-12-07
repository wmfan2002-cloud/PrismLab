import { useCallback, useRef, useState } from 'react';
import type { ApiClient } from '../api';
import type { MemberMention, ProjectSnapshot, TeamMember } from './types';

/** `unstarted`: the conversation has no project assistant yet, so there is no team to name from. */
export type MentionTeamStatus = 'unstarted' | 'loading' | 'error' | 'ready';
export type ComposerTextEdit = { start?: number; end?: number; inputType?: string };
export type MemberMentionPick = MemberMention & { source?: { start: number; end: number } };
export type MentionHistory = { text: string; members: MemberMentionPick[] }[];

const QUERY_LIMIT = 32;
const escapeLabel = (label: string) => label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/**
 * The @ the caret is typing after, with the text between them. A full-width ＠ from a Chinese IME counts too. An @ right
 * after a Latin letter, digit, `_` or `.` (an e-mail address) does not open the menu; Chinese text before it does.
 */
export function mentionQuery(text: string, caret: number | null): { start: number; query: string } | null {
  if (caret === null) return null;
  const from = Math.max(0, caret - QUERY_LIMIT - 1);
  const before = text.slice(from, caret);
  const index = Math.max(before.lastIndexOf('@'), before.lastIndexOf('＠'));
  if (index < 0) return null;
  const start = from + index;
  const query = text.slice(start + 1, caret);
  if (query.length > QUERY_LIMIT || /\s/.test(query)) return null;
  if (start > 0 && /[A-Za-z0-9_.]/.test(text[start - 1])) return null;
  return { start, query };
}

/** Team members whose label, runtime or model contains the query, in roster order. */
export function mentionMatches(members: readonly TeamMember[], query: string): TeamMember[] {
  const needle = query.toLowerCase();
  return members.filter(member => [member.label, member.runtime, member.model ?? ''].some(value => value.toLowerCase().includes(needle)));
}

/**
 * The picked members whose `@label` is still in the text, in pick order: the one rule the chips, the queue and the send
 * use. A label followed by a letter, digit, `_` or a domain tail does not count, and the longest label wins. Picks that
 * share a label (two instances left with the runtime's default name) count only as many times as `@label` is written,
 * the latest picks first, so one written name never sends two instances.
 */
export function activeMentions(text: string, picks: readonly MemberMentionPick[]): MemberMention[] {
  return boundMentions(text, picks).map(({ instance_id, label }) => ({ instance_id, label }));
}

/** Old drafts gain exact spans once. Subsequent edits never bind a freshly typed or pasted name to an old pick. */
export function boundMentions(text: string, picks: readonly MemberMentionPick[]): MemberMentionPick[] {
  const labels = [...new Set(picks.map(item => item.label).filter(Boolean))].sort((left, right) => right.length - left.length);
  if (!labels.length) return [];
  const token = new RegExp(`@(${labels.map(escapeLabel).join('|')})(?![\\p{L}\\p{N}_]|\\.[A-Za-z0-9])`, 'gu');
  const written = [...text.matchAll(token)].map(match => ({ label: match[1], start: match.index!, end: match.index! + match[0].length }));
  const used = new Set<number>(); const kept = new Map<number, MemberMentionPick>();
  // Already-bound picks own their source first; a duplicate label is never inferred from another occurrence.
  for (let index = 0; index < picks.length; index++) {
    const pick = picks[index]; if (!pick.source) continue;
    const position = written.findIndex((span, at) => !used.has(at) && span.label === pick.label && span.start === pick.source!.start && span.end === pick.source!.end);
    if (position >= 0) { used.add(position); kept.set(index, pick); }
  }
  for (let index = picks.length - 1; index >= 0; index--) {
    const pick = picks[index]; if (pick.source) continue;
    let position = -1;
    for (let at = written.length - 1; at >= 0; at--) if (!used.has(at) && written[at].label === pick.label) { position = at; break; }
    if (position >= 0) { used.add(position); const span = written[position]; kept.set(index, { ...pick, source: { start: span.start, end: span.end } }); }
  }
  return picks.flatMap((_, index) => kept.has(index) ? [kept.get(index)!] : []);
}

/** Project a real text edit onto picked spans. Overlapping edits remove the binding, not the user's text or undo. */
export function editMentionPicks(previous: string, next: string, picks: readonly MemberMentionPick[], edit?: ComposerTextEdit): MemberMentionPick[] {
  let start = 0; while (start < previous.length && start < next.length && previous[start] === next[start]) start++;
  let end = previous.length; let nextEnd = next.length;
  while (end > start && nextEnd > start && previous[end - 1] === next[nextEnd - 1]) { end--; nextEnd--; }
  if (edit?.start !== undefined && edit.end !== undefined) {
    let a = edit.start; let b = edit.end;
    if (a === b && edit.inputType === 'deleteContentBackward') a = Math.max(0, a - (/[\uDC00-\uDFFF]/.test(previous[a - 1] ?? '') ? 2 : 1));
    if (a === b && edit.inputType === 'deleteContentForward') b = Math.min(previous.length, b + (/[\uD800-\uDBFF]/.test(previous[b] ?? '') ? 2 : 1));
    const inserted = next.length - (previous.length - (b - a));
    if (inserted >= 0 && previous.slice(0, a) === next.slice(0, a) && previous.slice(b) === next.slice(a + inserted)) { start = a; end = b; nextEnd = a + inserted; }
  }
  const delta = nextEnd - end;
  const projected = boundMentions(previous, picks).flatMap(pick => {
    const source = pick.source!;
    if (source.end <= start) return [pick];
    if (source.start >= end) return [{ ...pick, source: { start: source.start + delta, end: source.end + delta } }];
    return [];
  });
  return boundMentions(next, projected);
}

/** Keep only local undo identities. Ordinary typing and pasting cannot resurrect a removed assignment. */
export function rememberMentionText(history: MentionHistory | undefined, text: string, members: MemberMentionPick[]): MentionHistory {
  const previous = history ?? [];
  const last = previous.at(-1);
  if (last?.text === text && JSON.stringify(last.members) === JSON.stringify(members)) return previous;
  return [...previous.slice(-23), { text, members }];
}

/** Replaces the typed `@query` with `@label ` and returns where the caret goes. */
export function insertMention(text: string, range: { start: number; end: number }, label: string): { text: string; caret: number } {
  const rest = text.slice(range.end);
  const gap = /^\s/.test(rest) ? '' : ' ';
  const inserted = `@${label}${gap}`;
  return { text: text.slice(0, range.start) + inserted + rest, caret: range.start + inserted.length + (gap ? 0 : 1) };
}

/**
 * The conversation's current team for the @ menu, read when the menu opens and again once the conversation has moved on.
 * The last roster stays shown while a newer one loads; the service checks the team again on send.
 */
export function useMentionTeam(api: ApiClient, project: ProjectSnapshot, connected: boolean) {
  const owner = JSON.stringify([project.project_id, project.conversation_id ?? null, project.coordinator?.instance_id ?? null]);
  const started = !!project.coordinator;
  const [team, setTeam] = useState<{ owner: string; version: string; members: TeamMember[] } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const flight = useRef<string | null>(null);
  const latest = useRef({ api, owner, projectId: project.project_id, version: project.version, ready: started && connected, team });
  latest.current = { api, owner, projectId: project.project_id, version: project.version, ready: started && connected, team };
  const load = useCallback(() => {
    const now = latest.current;
    if (!now.ready || now.team?.owner === now.owner && now.team.version === now.version) return;
    const request = `${now.owner}|${now.version}`;
    if (flight.current === request) return;
    flight.current = request;
    now.api.team(now.projectId)
      .then(result => { if (latest.current.owner === now.owner) { setTeam({ owner: now.owner, version: now.version, members: result.members }); setFailed(null); } })
      .catch(() => { if (latest.current.owner === now.owner) setFailed(now.owner); })
      .finally(() => { if (flight.current === request) flight.current = null; });
  }, []);
  const members = team?.owner === owner ? team.members : null;
  const status: MentionTeamStatus = !started ? 'unstarted' : members ? 'ready' : failed === owner || !connected ? 'error' : 'loading';
  return { members, status, load };
}
