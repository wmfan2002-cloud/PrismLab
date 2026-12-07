import { memo, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Brain, ChevronRight, Workflow } from 'lucide-react';
import { groupTurnItems, isGroupableActivity, type TurnItem } from '../feed/feedStore';
import type { ActivitySummary, FeedMessage, TurnView } from '../feed/types';
import { assignmentMessage } from '../AssignmentMessage';
import ActivityGroup, { ActivityBranch, groupStatus, groupTitle } from './ActivityGroup';
import ActivityRow from './ActivityRow';
import { activityHierarchy, activitySubtree, type ActivityHierarchy } from './activityHierarchy';
import AssistantText from './AssistantText';
import AutoApprovalRow, { isAutoApproval } from './AutoApprovalRow';
import LegacyToolRow from './LegacyToolRow';
import PrismLabActivityIcon from './PrismLabActivityIcon';
import ReasoningBlock from './ReasoningBlock';
import { useDisclosure, useDisclosureAnyOpen, useDisclosureExplicitOpen, useDisclosureOpenKeySignature, useNow, useTranscript } from './context';
import { activityIcon, dedupeAdjacentLabStatus, labToolName, processDuration } from './presentation';

type TextItem = Extract<TurnItem, { kind: 'text' }>;
type Section = { kind: 'process'; key: string; items: TurnItem[] } | { kind: 'record'; key: string; item: TurnItem; items: [TurnItem] };
type RenderMessage = (message: FeedMessage) => ReactNode;
const itemKey = (item: TurnItem) => item.kind === 'activity' ? `activity:${item.activity.id}` : `message:${item.message.id}`;
/** A routine Lab record of Automatic mode: part of the process it happened in, not a statement of its own. */
const routine = (item: TurnItem) => item.kind === 'message' && isAutoApproval(item.message);

/** Reading inside a process pins the exposed statement immediately before it, not a nested commentary message. */
function readingBoundary(root: HTMLElement, target: Node | null): string | null {
  const element = target instanceof Element ? target : target?.parentElement;
  if (!element || !root.contains(element)) return null;
  const process = element.closest<HTMLElement>('.turn-process');
  if (process) return process.dataset.processBoundary ?? null;
  const text = element.closest<HTMLElement>('.assistant-text[data-transcript-anchor]');
  return text?.parentElement === root ? text.dataset.transcriptAnchor?.slice('message:'.length) ?? null : null;
}

const LOOKUPS: ReadonlySet<string> = new Set(['lab_team', 'lab_task_status', 'lab_plan_status']);
const DISPATCH_BATCHES: ReadonlySet<string> = new Set(['lab_dispatch_batch', 'lab_continue_batch', 'lab_dispatch_rule_batch']);
/**
 * A batch whose whole result is visible and has no refused or unprocessed item: each of its items already shows its
 * own assignment line or approval card. A batch with any such item, or whose result is cut or hidden, keeps its line.
 */
function settledBatch(activity: ActivitySummary) {
  const preview = activity.output_preview;
  return !!preview && !preview.truncated && preview.text.includes('"counts":')
    && !preview.text.includes('"state":"refused"') && !preview.text.includes('"state":"not_attempted"');
}
/**
 * A settled roster or status lookup changes nothing, and a settled dispatch is already shown by its assignment line
 * (`goals`, matched on the goal the call summarises, which the server may have shortened). These calls read as process;
 * reviews, answers, messages and anything unsettled keep a line of their own.
 */
function processLabCall(activity: ActivitySummary, goals: readonly string[]) {
  if (activity.kind !== 'lab_tool' || activity.status !== 'completed' || activity.flags.unsupported_shape) return false;
  const name = labToolName(activity.tool_name);
  if (name && LOOKUPS.has(name)) return true;
  if (name && DISPATCH_BATCHES.has(name)) return settledBatch(activity);
  const summary = activity.summary.replace(/(…|\.{3})$/, '');
  return name === 'lab_dispatch' && !!summary && goals.some(goal => goal.startsWith(summary));
}

/** Questions, incoming messages, formal actions, approval gates and unknown activity stay outside process folds. */
function sections(items: TurnItem[]): Section[] {
  const result: Section[] = []; let pending: TurnItem[] = [];
  const goals = items.flatMap(item => { const goal = item.kind === 'message' ? assignmentMessage(item.message)?.requirements.goal : undefined; return goal ? [goal] : []; });
  const flush = () => { if (pending.length) result.push({ kind: 'process', key: itemKey(pending[0]), items: pending }); pending = []; };
  for (const item of items) {
    if (item.kind === 'text' || routine(item) || item.kind === 'activity' && (isGroupableActivity(item.activity) || processLabCall(item.activity, goals))) pending.push(item);
    else { flush(); result.push({ kind: 'record', key: itemKey(item), item, items: [item] }); }
  }
  flush(); return result;
}

/** One turn stays in sequence; each normal process segment leaves its last native statement outside the fold. */
const TurnContent = memo(function TurnContent({ turn, items, renderMessage, finalFooterExtra }: { turn: TurnView; items: TurnItem[]; renderMessage: RenderMessage; finalFooterExtra?: ReactNode }) {
  const last = items.at(-1);
  const streamingId = turn.state === 'running' && last?.kind === 'text' ? last.message.id : null;
  const finalTextId = finalFooterExtra && last?.kind === 'text' ? last.message.id : null;
  const hierarchy = useMemo(() => activityHierarchy(items.flatMap(item => item.kind === 'activity' ? [item.activity] : [])), [items]);
  const roots = useMemo(
    () => dedupeAdjacentLabStatus(
      items.filter(item => item.kind !== 'activity' || !hierarchy.nested.has(item.activity.id)),
      item => item.kind === 'message' ? item.message : null,
    ),
    [items, hierarchy],
  );
  const turnSections = useMemo(() => sections(roots), [roots]);
  return <div className="turn-body">{turnSections.map(section => section.kind === 'process'
    ? <ProcessSegment key={section.key} turn={turn} items={section.items} streamingId={streamingId} finalTextId={finalTextId} finalFooterExtra={finalFooterExtra} renderMessage={renderMessage} hierarchy={hierarchy}/>
    : <TurnRows key={section.key} turn={turn} items={section.items} streamingId={streamingId} renderMessage={renderMessage} hierarchy={hierarchy}/>)}</div>;
});
export default TurnContent;

type ProcessSegmentSubscriber = {
  getRoot: () => HTMLDivElement | null;
  hasActiveState: () => boolean;
  onSelectionChange: (selection: Selection | null, pointerPressed: boolean, pointerTarget: Node | null) => void;
  onFocusInOutside: () => void;
  onRelease: (selection: Selection | null, activeElement: Element | null, outsidePress: boolean) => void;
};

const segmentSubscribers = new Set<ProcessSegmentSubscriber>();
let sharedPointerPressed = false;
let sharedPointerTarget: Node | null = null;
let sharedReleaseFrame: number | null = null;

function rangeAncestors(selection: Selection | null): Node[] {
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) return [];
  const ancestors: Node[] = [];
  for (let index = 0; index < selection.rangeCount; index++) {
    ancestors.push(selection.getRangeAt(index).commonAncestorContainer);
  }
  return ancestors;
}

function elementMightIntersectSelection(element: HTMLDivElement | null, ancestors: readonly Node[]): boolean {
  if (!element || ancestors.length === 0) return false;
  for (const ancestor of ancestors) {
    if (element.contains(ancestor) || ancestor.contains(element)) return true;
  }
  return false;
}

function handleSharedSelectionChange() {
  const selection = document.getSelection();
  const ancestors = rangeAncestors(selection);
  for (const sub of segmentSubscribers) {
    if (!sub.hasActiveState() && !elementMightIntersectSelection(sub.getRoot(), ancestors)) continue;
    sub.onSelectionChange(selection, sharedPointerPressed, sharedPointerTarget);
  }
}

function handleSharedPointerDown(event: Event) {
  if (sharedReleaseFrame !== null) {
    window.cancelAnimationFrame(sharedReleaseFrame);
    sharedReleaseFrame = null;
  }
  sharedPointerPressed = true;
  sharedPointerTarget = event.target as Node | null;
}

function handleSharedFocusIn(event: Event) {
  if (sharedPointerPressed) return;
  const target = event.target as Node | null;
  for (const sub of segmentSubscribers) {
    if (!sub.hasActiveState()) continue;
    if (!sub.getRoot()?.contains(target)) sub.onFocusInOutside();
  }
}

function handleSharedRelease() {
  if (sharedReleaseFrame !== null) window.cancelAnimationFrame(sharedReleaseFrame);
  // A pointer release is followed by the native click. Fold only after that activation has reached its owner.
  sharedReleaseFrame = window.requestAnimationFrame(() => {
    sharedReleaseFrame = null;
    const hadPress = sharedPointerPressed;
    const capturedTarget = sharedPointerTarget;
    sharedPointerPressed = false;
    sharedPointerTarget = null;
    const selection = document.getSelection();
    const activeElement = document.activeElement;
    const ancestors = rangeAncestors(selection);
    for (const sub of segmentSubscribers) {
      const root = sub.getRoot();
      if (!sub.hasActiveState() && !elementMightIntersectSelection(root, ancestors)) continue;
      const outsidePress = hadPress && !(root && capturedTarget && root.contains(capturedTarget));
      sub.onRelease(selection, activeElement, outsidePress);
    }
  });
}

function subscribeProcessSegment(subscriber: ProcessSegmentSubscriber): () => void {
  const wasEmpty = segmentSubscribers.size === 0;
  segmentSubscribers.add(subscriber);
  if (wasEmpty) {
    document.addEventListener('selectionchange', handleSharedSelectionChange);
    document.addEventListener('pointerdown', handleSharedPointerDown, true);
    document.addEventListener('focusin', handleSharedFocusIn, true);
    document.addEventListener('pointerup', handleSharedRelease, true);
    document.addEventListener('pointercancel', handleSharedRelease, true);
    window.addEventListener('blur', handleSharedRelease);
  }
  return () => {
    segmentSubscribers.delete(subscriber);
    if (segmentSubscribers.size === 0) {
      document.removeEventListener('selectionchange', handleSharedSelectionChange);
      document.removeEventListener('pointerdown', handleSharedPointerDown, true);
      document.removeEventListener('focusin', handleSharedFocusIn, true);
      document.removeEventListener('pointerup', handleSharedRelease, true);
      document.removeEventListener('pointercancel', handleSharedRelease, true);
      window.removeEventListener('blur', handleSharedRelease);
      if (sharedReleaseFrame !== null) {
        window.cancelAnimationFrame(sharedReleaseFrame);
        sharedReleaseFrame = null;
      }
      sharedPointerPressed = false;
      sharedPointerTarget = null;
    }
  };
}

function ProcessSegment({ turn, items, streamingId, finalTextId, finalFooterExtra, renderMessage, hierarchy }: { turn: TurnView; items: TurnItem[]; streamingId: string | null; finalTextId: string | null; finalFooterExtra?: ReactNode; renderMessage: RenderMessage; hierarchy: ActivityHierarchy }) {
  const root = useRef<HTMLDivElement>(null); const localPressed = useRef(false); const selectingText = useRef(false);
  const { disclosures } = useTranscript(); const processBoundaries = useRef(new Map<string, string | null>());
  const candidateProcessKeys = useMemo(
    () => items.flatMap(item => (item.kind === 'activity' ? [`process:activity:${item.activity.id}`] : [])),
    [items],
  );
  const openProcessSignature = useDisclosureOpenKeySignature(candidateProcessKeys);
  const [focusedBoundary, setFocusedBoundaryState] = useState<string | null>(null);
  const [pointerBoundary, setPointerBoundaryState] = useState<string | null>(null);
  const [selectedBoundaries, setSelectedBoundariesState] = useState<string[]>([]);
  const focusedRef = useRef<string | null>(focusedBoundary); focusedRef.current = focusedBoundary;
  const pointerRef = useRef<string | null>(pointerBoundary); pointerRef.current = pointerBoundary;
  const selectedRef = useRef<string[]>(selectedBoundaries); selectedRef.current = selectedBoundaries;

  const setFocusedBoundary = (value: string | null) => {
    focusedRef.current = value;
    setFocusedBoundaryState(current => (current === value ? current : value));
  };
  const setPointerBoundary = (value: string | null) => {
    pointerRef.current = value;
    setPointerBoundaryState(current => (current === value ? current : value));
  };
  const setSelectedBoundaries = (next: string[]) => {
    const current = selectedRef.current;
    if (current.length === next.length && current.every((id, index) => id === next[index])) return;
    selectedRef.current = next;
    setSelectedBoundariesState(next);
  };

  useEffect(() => {
    function syncSelection(selection: Selection | null, pointerPressed: boolean, pointerTarget: Node | null) {
      const element = root.current;
      const isPressed = pointerPressed || localPressed.current;
      const outsidePress = pointerPressed && !(element && pointerTarget && element.contains(pointerTarget));
      if (isPressed && (outsidePress || !selection || selection.isCollapsed)) return;
      const selected = new Set<string>();
      if (element && selection && !selection.isCollapsed) {
        for (let index = 0; index < selection.rangeCount; index++) {
          const range = selection.getRangeAt(index);
          for (const child of element.children) if (range.intersectsNode(child)) {
            const boundary = readingBoundary(element, child); if (boundary) selected.add(boundary);
          }
        }
      } else if (!isPressed && selectingText.current) {
        setPointerBoundary(null);
      }
      setSelectedBoundaries([...selected]);
    }

    const unsubscribe = subscribeProcessSegment({
      getRoot: () => root.current,
      hasActiveState: () =>
        focusedRef.current !== null
        || pointerRef.current !== null
        || selectedRef.current.length > 0
        || localPressed.current
        || selectingText.current,
      onSelectionChange: syncSelection,
      onFocusInOutside: () => {
        setFocusedBoundary(null);
        setPointerBoundary(null);
      },
      onRelease: (selection, activeElement, outsidePress) => {
        localPressed.current = false;
        if (outsidePress || (selectingText.current && Boolean(selection?.isCollapsed))) {
          setPointerBoundary(null);
        }
        if (!root.current?.contains(activeElement)) {
          setFocusedBoundary(null);
        }
        syncSelection(selection, false, null);
      },
    });
    return () => {
      unsubscribe();
      localPressed.current = false;
    };
  }, []);
  const { blocks, held, lastText } = useMemo(() => {
    // Keep only boundaries currently used by focus, process inspection or a non-collapsed text selection.
    const nextHeld = new Set([focusedBoundary, pointerBoundary, ...selectedBoundaries].filter((id): id is string => id !== null));
    for (const [process, boundary] of processBoundaries.current) if (boundary !== null && disclosures.get(process) === true) nextHeld.add(boundary);
    const nextLastText = [...items].reverse().find((item): item is TextItem => item.kind === 'text');
    const hasActivity = items.some(item => item.kind === 'activity');
    const nextBlocks: ({ kind: 'text'; item: TextItem } | { kind: 'process'; key: string; items: TurnItem[]; beforeText: string | null } | { kind: 'rows'; key: string; items: TurnItem[] })[] = [];
    let pending: TurnItem[] = []; let beforeText: string | null = null;
    function flush() {
      if (!pending.length) return;
      const firstActivity = pending.find(item => item.kind === 'activity');
      if (firstActivity) nextBlocks.push({ kind: 'process', key: `process:${itemKey(firstActivity)}`, items: pending, beforeText });
      else {
        // No tool call to fold them under: routine records still take one line, in place.
        let records: TurnItem[] = [];
        const emit = () => { if (records.length) nextBlocks.push({ kind: 'rows', key: `rows:${itemKey(records[0])}`, items: records }); records = []; };
        for (const item of pending) {
          if (item.kind === 'text') { emit(); nextBlocks.push({ kind: 'text', item }); beforeText = item.message.id; }
          else records.push(item);
        }
        emit();
      }
      pending = [];
    }
    for (const item of items) {
      if (item.kind === 'text' && (!hasActivity || item.message.id === nextLastText?.message.id || nextHeld.has(item.message.id))) {
        flush(); nextBlocks.push({ kind: 'text', item }); beforeText = item.message.id;
      } else pending.push(item);
    }
    flush();
    return { blocks: nextBlocks, held: nextHeld, lastText: nextLastText };
  }, [items, focusedBoundary, pointerBoundary, selectedBoundaries, openProcessSignature, disclosures]);
  useLayoutEffect(() => {
    // Keep an explicitly opened process under the same parent when focus moves to a task or another record.
    const nextEntries: (readonly [string, string | null])[] = [];
    for (const block of blocks) {
      if (block.kind === 'process') nextEntries.push([block.key, block.beforeText]);
    }
    const prev = processBoundaries.current;
    if (
      prev.size === nextEntries.length
      && nextEntries.every(([key, boundary]) => prev.has(key) && prev.get(key) === boundary)
    ) {
      return;
    }
    processBoundaries.current = new Map(nextEntries);
  }, [blocks]);
  return <div ref={root} className="turn-segment" onPointerDownCapture={event => {
    localPressed.current = true;
    const target = event.target as HTMLElement;
    selectingText.current = !!target.closest('.assistant-text') && !target.closest('.turn-process');
    setPointerBoundary(readingBoundary(event.currentTarget, target));
  }} onWheelCapture={event => {
    selectingText.current = false; setPointerBoundary(readingBoundary(event.currentTarget, event.target as Node));
  }} onFocusCapture={event => {
    setFocusedBoundary(readingBoundary(event.currentTarget, event.target as Node));
    if (!localPressed.current && !sharedPointerPressed) setPointerBoundary(null);
  }} onBlurCapture={event => {
    const target = event.relatedTarget as Node | null;
    const isPressed = localPressed.current || sharedPointerPressed;
    if (isPressed && (!target || !event.currentTarget.contains(target))) return;
    setFocusedBoundary(readingBoundary(event.currentTarget, target));
    if (!target || !event.currentTarget.contains(target)) { if (!isPressed) setPointerBoundary(null); }
  }}>{blocks.map(block => {
    if (block.kind === 'process') {
      // Singleton bypass: a single reasoning block or single standalone activity without nested children renders directly.
      const only = block.items.length === 1 ? block.items[0] : null;
      if (only && only.kind === 'activity' && (hierarchy.children.get(only.activity.id)?.length ?? 0) === 0) {
        return only.activity.kind === 'reasoning'
          ? <ReasoningBlock key={only.activity.id} activity={only.activity} turnState={turn.state}/>
          : <ActivityRow key={only.activity.id} activity={only.activity} turnState={turn.state} parentUnlinked={hierarchy.unlinked.has(only.activity.id)}/>;
      }
      return <TurnProcess key={block.key} processKey={block.key} beforeText={block.beforeText} turn={turn} items={block.items} renderMessage={renderMessage} hierarchy={hierarchy}/>;
    }
    if (block.kind === 'rows') {
      return <TurnRows key={block.key} turn={turn} items={block.items} streamingId={null} renderMessage={renderMessage} hierarchy={hierarchy}/>;
    }
    const isFinal = block.item.message.id === finalTextId;
    return <AssistantText
      key={block.item.message.id}
      messageId={block.item.message.id}
      text={block.item.message.text}
      streaming={block.item.message.id === streamingId}
      actions={block.item.message.id === lastText?.message.id || held.has(block.item.message.id)}
      footerExtra={isFinal ? finalFooterExtra : undefined}
    />;
  })}</div>;
}

/** One calm 28px disclosure for multi-step process segments; flattened once settled or inspected. */
function TurnProcess({ processKey, beforeText, turn, items, renderMessage, hierarchy }: { processKey: string; beforeText: string | null; turn: TurnView; items: TurnItem[]; renderMessage: RenderMessage; hierarchy: ActivityHierarchy }) {
  const panel = useId();
  const [inspected, setInspected] = useState(false);
  const activities = useMemo(
    () => activitySubtree(items.flatMap(item => item.kind === 'activity' ? [item.activity] : []), hierarchy),
    [items, hierarchy],
  );
  const leafDisclosureIds = useMemo(
    () => activities.flatMap(item => [item.id, `group:${item.id}`]),
    [activities],
  );
  // Keep streaming tool processes collapsed by default; expand automatically only when a call
  // needs user attention (awaiting approval / failed) or the user already inspected / opened a row.
  const needsAttention = activities.some(
    item => item.kind !== 'reasoning' && item.kind !== 'plan'
      && (item.status === 'awaiting_approval' || item.status === 'failed'),
  );
  const expandedLeaf = useDisclosureAnyOpen(leafDisclosureIds);
  const explicitlyOpened = useDisclosureExplicitOpen(processKey);
  const [open, toggle] = useDisclosure(processKey, needsAttention || inspected || expandedLeaf);
  const status = groupStatus(activities, turn.state);
  const title = groupTitle(activities, turn.state);
  const activeActivity = turn.state === 'running' ? [...activities].reverse().find(item => item.status === 'started') : undefined;
  const isLive = turn.state === 'running' && (!!activeActivity || status.tone === 'running');
  const now = useNow(isLive);
  const elapsed = processDuration(activities, turn.state, now);
  const hasLabTool = activities.some(item => item.kind === 'lab_tool');
  const onlyReasoning = activities.length > 0 && activities.every(item => item.kind === 'reasoning');
  const Icon = activeActivity
    ? activityIcon(activeActivity)
    : hasLabTool
      ? PrismLabActivityIcon
      : onlyReasoning
        ? Brain
        : Workflow;
  const processState = turn.state === 'running' && !inspected && !explicitlyOpened && !expandedLeaf ? 'streaming' : 'expanded';
  return <details className={`turn-process tone-${status.tone}`} open={open} data-transcript-anchor={processKey} data-process-boundary={beforeText ?? undefined} onToggle={event => {
    // Also persist an external directory jump opening this native disclosure.
    if (event.target === event.currentTarget && event.currentTarget.open !== open) toggle();
  }}>
    <summary className="turn-process-summary" aria-controls={panel} onClick={event => { event.preventDefault(); toggle(); }}>
      <Icon className="activity-icon" size={14} aria-hidden/>
      <span className={`turn-process-description${isLive ? ' is-live' : ''}`} title={title}>{title}</span>
      {elapsed && <span className="turn-process-elapsed">· {elapsed}</span>}
      {status.label && <span className="activity-status"><span className="activity-dot" aria-hidden/><span className="activity-status-text" title={status.label}>{status.label}</span></span>}
      <ChevronRight className="activity-chevron" size={14} aria-hidden/>
    </summary>
    <div className="turn-process-scroll" data-process-scroll data-process-state={processState} id={panel} tabIndex={processState === 'streaming' ? 0 : undefined} role="region" aria-label="处理过程记录"
      onFocusCapture={() => setInspected(true)} onPointerDownCapture={() => setInspected(true)} onScroll={event => { if (event.currentTarget.scrollTop > 0) setInspected(true); }}>
      <TurnRows turn={turn} items={items} streamingId={null} renderMessage={renderMessage} process hierarchy={hierarchy}/>
    </div>
  </details>;
}

function TurnRows({ turn, items, renderMessage, streamingId, process = false, hierarchy }: { turn: TurnView; items: TurnItem[]; renderMessage: RenderMessage; streamingId: string | null; process?: boolean; hierarchy: ActivityHierarchy }) {
  // Automatic approvals of this stretch are one line after its calls, so they neither split a group of calls nor
  // repeat the same paragraph once per call.
  const approvals = items.flatMap(item => item.kind === 'message' && isAutoApproval(item.message) ? [item.message] : []);
  const rows = dedupeAdjacentLabStatus(
    approvals.length ? items.filter(item => !routine(item)) : items,
    item => item.kind === 'message' ? item.message : null,
  );
  return <>{groupTurnItems(rows).map(item => {
    switch (item.kind) {
      case 'text': return <AssistantText key={item.message.id} messageId={item.message.id} text={item.message.text} streaming={item.message.id === streamingId} actions={!process}/>;
      case 'message': return <div className="turn-message" key={item.message.id}>{renderMessage(item.message)}</div>;
      case 'legacy_tool': return <LegacyToolRow key={item.message.id} message={item.message}/>;
      case 'group': return <ActivityGroup key={item.key} groupKey={item.key} activities={item.activities} turnState={turn.state} embedded={process} hierarchy={hierarchy}/>;
      case 'activity': return isGroupableActivity(item.activity)
        ? <ActivityGroup key={`group:${item.activity.id}`} groupKey={`group:${item.activity.id}`} activities={[item.activity]} turnState={turn.state} embedded={process} hierarchy={hierarchy}/>
        : item.activity.kind === 'reasoning'
        ? <ReasoningBlock key={item.activity.id} activity={item.activity} turnState={turn.state}/>
        : <ActivityBranch key={item.activity.id} activity={item.activity} turnState={turn.state} hierarchy={hierarchy}/>;
    }
  })}{approvals.length > 0 && <AutoApprovalRow messages={approvals}/>}</>;
}
