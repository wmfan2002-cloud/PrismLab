import { compareDecimal } from '../feed/feedStore';
import type { ActivitySummary } from '../feed/types';

export type ActivityHierarchy = {
  children: ReadonlyMap<string, readonly ActivitySummary[]>;
  nested: ReadonlySet<string>;
  unlinked: ReadonlySet<string>;
};

function sameScope(left: ActivitySummary, right: ActivitySummary) {
  return left.turn_id === right.turn_id && left.instance_id === right.instance_id && left.role === right.role
    && left.task_id === right.task_id && left.run_id === right.run_id && left.revision === right.revision;
}

/** Native parent identities only; missing parents stay readable until a later feed page loads them. */
export function activityHierarchy(activities: readonly ActivitySummary[]): ActivityHierarchy {
  const byId = new Map(activities.map(activity => [activity.id, activity]));
  const parents = new Map<string, string>(); const unlinked = new Set<string>();
  for (const activity of activities) {
    if (!activity.parent_activity_id) continue;
    const parent = byId.get(activity.parent_activity_id);
    if (!parent || parent.id === activity.id || !sameScope(activity, parent)
      || activity.kind === 'reasoning' || activity.kind === 'plan' || parent.kind === 'reasoning' || parent.kind === 'plan') {
      unlinked.add(activity.id); continue;
    }
    parents.set(activity.id, parent.id);
  }
  // A malformed relationship never hides a record or creates recursive UI.
  const cyclic = new Set<string>();
  for (const id of parents.keys()) {
    const seen = new Set<string>(); let cursor: string | undefined = id;
    while (cursor !== undefined) {
      if (seen.has(cursor)) { for (const item of seen) cyclic.add(item); break; }
      seen.add(cursor); cursor = parents.get(cursor);
    }
  }
  const children = new Map<string, ActivitySummary[]>(); const nested = new Set<string>();
  for (const activity of activities) {
    const parent = parents.get(activity.id);
    if (!parent) continue;
    if (cyclic.has(activity.id)) { unlinked.add(activity.id); continue; }
    const siblings = children.get(parent) ?? [];
    siblings.push(activity); children.set(parent, siblings); nested.add(activity.id);
  }
  return { children, nested, unlinked };
}

/** Count and summarise each reported call once, in its original first-observed order. */
export function activitySubtree(roots: readonly ActivitySummary[], hierarchy?: ActivityHierarchy): ActivitySummary[] {
  if (!hierarchy) return [...roots];
  const result: ActivitySummary[] = []; const seen = new Set<string>(); const pending = [...roots];
  while (pending.length) {
    const activity = pending.pop()!;
    if (seen.has(activity.id)) continue;
    seen.add(activity.id); result.push(activity);
    pending.push(...(hierarchy.children.get(activity.id) ?? []));
  }
  return result.sort((left, right) => compareDecimal(left.order, right.order) || (left.id < right.id ? -1 : left.id > right.id ? 1 : 0));
}
