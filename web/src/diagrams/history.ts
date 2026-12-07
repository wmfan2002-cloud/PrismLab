import type { DiagramEdge, DiagramNode, DiagramPage } from './types';

export const MAX_HISTORY_ENTRIES = 100;

export interface HistoryState<T> {
  past: T[];
  present: T;
  future: T[];
}

export function createHistory<T>(initial: T): HistoryState<T> {
  return {
    past: [],
    present: initial,
    future: [],
  };
}

export function pushHistory<T>(state: HistoryState<T>, next: T, maxEntries = MAX_HISTORY_ENTRIES): HistoryState<T> {
  if (Object.is(state.present, next)) {
    return state;
  }
  const past = [...state.past, state.present];
  const trimmedPast = past.length > maxEntries ? past.slice(past.length - maxEntries) : past;
  return {
    past: trimmedPast,
    present: next,
    future: [],
  };
}

export function replaceHistoryPresent<T>(state: HistoryState<T>, next: T): HistoryState<T> {
  if (Object.is(state.present, next)) {
    return state;
  }
  return {
    ...state,
    present: next,
  };
}

export function undoHistory<T>(state: HistoryState<T>): HistoryState<T> {
  if (state.past.length === 0) {
    return state;
  }
  const previous = state.past[state.past.length - 1];
  return {
    past: state.past.slice(0, -1),
    present: previous,
    future: [state.present, ...state.future].slice(0, MAX_HISTORY_ENTRIES),
  };
}

export function redoHistory<T>(state: HistoryState<T>): HistoryState<T> {
  if (state.future.length === 0) {
    return state;
  }
  const [next, ...restFuture] = state.future;
  return {
    past: [...state.past, state.present].slice(-MAX_HISTORY_ENTRIES),
    present: next,
    future: restFuture,
  };
}

export function canUndo<T>(state: HistoryState<T>): boolean {
  return state.past.length > 0;
}

export function canRedo<T>(state: HistoryState<T>): boolean {
  return state.future.length > 0;
}

function fingerprintNode(node: DiagramNode): string {
  return JSON.stringify([
    node.label,
    node.shape,
    Math.round(node.x * 10) / 10,
    Math.round(node.y * 10) / 10,
    Math.round(node.width * 10) / 10,
    Math.round(node.height * 10) / 10,
    node.parent,
    node.fillColor ?? '',
    node.strokeColor ?? '',
    node.fontColor ?? '',
    node.strokeWidth ?? '',
    node.dashed ? 1 : 0,
    node.fontSize ?? '',
    node.fontStyle ?? '',
    node.align ?? '',
    node.opacity ?? '',
    node.swimlaneStartSize ?? '',
  ]);
}

function fingerprintEdge(edge: DiagramEdge): string {
  return JSON.stringify([
    edge.label,
    edge.source ?? '',
    edge.target ?? '',
    edge.parent,
    edge.routing,
    edge.startArrow,
    edge.endArrow,
    edge.sourcePort ?? '',
    edge.targetPort ?? '',
    edge.strokeColor ?? '',
    edge.fontColor ?? '',
    edge.strokeWidth ?? '',
    edge.dashed ? 1 : 0,
    edge.fontSize ?? '',
    edge.waypoints.map(pt => [Math.round(pt.x), Math.round(pt.y)]),
    edge.sourcePoint ? [Math.round(edge.sourcePoint.x), Math.round(edge.sourcePoint.y)] : null,
    edge.targetPoint ? [Math.round(edge.targetPoint.x), Math.round(edge.targetPoint.y)] : null,
  ]);
}

export interface PageDiffResult {
  addedIds: Set<string>;
  updatedIds: Set<string>;
}

/**
 * Diffs two diagram pages so live Agent updates highlight newly added and modified cells.
 */
export function diffDiagramPages(
  prev: DiagramPage | null | undefined,
  next: DiagramPage | null | undefined
): PageDiffResult {
  const addedIds = new Set<string>();
  const updatedIds = new Set<string>();

  if (!next) {
    return { addedIds, updatedIds };
  }
  if (!prev) {
    return { addedIds, updatedIds };
  }

  const prevNodes = new Map<string, string>();
  for (const node of prev.nodes) {
    prevNodes.set(node.id, fingerprintNode(node));
  }
  for (const node of next.nodes) {
    const previous = prevNodes.get(node.id);
    if (previous === undefined) {
      addedIds.add(node.id);
    } else if (previous !== fingerprintNode(node)) {
      updatedIds.add(node.id);
    }
  }

  const prevEdges = new Map<string, string>();
  for (const edge of prev.edges) {
    prevEdges.set(edge.id, fingerprintEdge(edge));
  }
  for (const edge of next.edges) {
    const previous = prevEdges.get(edge.id);
    if (previous === undefined) {
      addedIds.add(edge.id);
    } else if (previous !== fingerprintEdge(edge)) {
      updatedIds.add(edge.id);
    }
  }

  return { addedIds, updatedIds };
}
