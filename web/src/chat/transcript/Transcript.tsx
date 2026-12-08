import { memo, useCallback, useMemo, useRef, type ReactNode } from 'react';
import { CircleHelp } from 'lucide-react';
import MessageView, { WorkspaceImageLoaderContext, type WorkspaceImageLoader } from '../MessageView';
import { isDeliveryAlert, messageDeliveryLabel, messageRetirement } from '../messageDelivery';
import { assignmentMessage } from '../AssignmentMessage';
import TaskLine from '../TaskLine';
import SummaryReportView from '../SummaryReportView';
import type { AgentInstance, ProjectSnapshot, QuestionRecord, SummaryReport, WorkerCard } from '../types';
import { questionMessage, questionMessageIndex } from '../questionMessages';
import QuestionMessageView from '../QuestionMessageView';
import QuestionPromptCard, { questionPromptMessage, type QuestionPromptState } from '../QuestionPromptCard';
import { buildTranscript, runKey, scopeFeed, type FeedState, type RunEntry, type TranscriptEntry } from '../feed/feedStore';
import { scopeKey } from '../feed/useProjectFeed';
import type { FeedMessage, FeedScope, RunActivity, TurnView } from '../feed/types';
import ActivityRow from './ActivityRow';
import LabLifecycleRow, { parseRoutineLabLifecycle } from './LabLifecycleRow';
import LegacyToolRow from './LegacyToolRow';
import RunReference, { type WorkerLabel } from './RunReference';
import TurnBlock from './TurnBlock';
import { nativeQuestionStatus } from '../nativeQuestion';
import { TranscriptProvider, type TranscriptCallbacks, type TranscriptLoaders } from './context';
import { dedupeAdjacentLabStatus, isHiddenInternalRecoveryNoise } from './presentation';

export type TranscriptProps = TranscriptCallbacks & {
  feed: FeedState; scope: FeedScope; instances: AgentInstance[];
  workers?: WorkerCard[];
  /** Coordinator summary reports (snapshot `summary_reports`); main scope only, ignored in a run view. */
  reports?: SummaryReport[];
  /** Question records (snapshot `question_history` + `pending_questions`); question message ids equal question ids. */
  questions?: ProjectSnapshot['pending_questions'];
  /** Persisted answer command identities; absent history never causes prose-based inference. */
  questionHistory?: QuestionRecord[];
  /** Authoritative worker state label (ProjectChat's `workerState`); injected to avoid an import cycle. */
  describeWorker?: (worker: WorkerCard) => WorkerLabel;
  /** The host supplies current connectivity and this exact Run's pause/question/approval guards. */
  canObserveRun?: (run: RunActivity, worker: WorkerCard | undefined) => boolean;
  /** Slot for user/Lab/routed records; defaults to MessageView plus a "代答" entry for open questions. */
  renderMessage?: (message: FeedMessage) => ReactNode;
  /** Slot for formal summary reports; defaults to SummaryReportView. */
  renderSummary?: (report: SummaryReport) => ReactNode;
  loaders?: TranscriptLoaders;
  onOpenOutputs?: (taskId: string, runId: string) => void;
  /** Optional authenticated workspace image loader for sent image file_refs thumbnails & Lightbox. */
  loadWorkspaceImage?: WorkspaceImageLoader;
  /** Optional precomputed result of `buildTranscript(scopeFeed(feed, scope), reports)` to avoid running it twice. */
  precomputedTranscript?: TranscriptEntry[];
  empty?: ReactNode;
};
const NONE: never[] = [];
type DisplayEntry = TranscriptEntry | { kind: 'lab_lifecycle'; key: string; messages: FeedMessage[] };

/** Shared conversation renderer for the main chat (`scope="main"`) and a run view (`scope={{ task, run }}`). */
function Transcript(props: TranscriptProps) {
  const { instances, loaders, loadWorkspaceImage, onOpenTask, onOpenRun, onOpenApproval, onOpenQuestion, onQuote, onReuse, draftActionsDisabled, onOpenFile, fileActionsDisabled, onRetryTurn, retryDisabled, isBookmarked, onToggleBookmark, onForkMessage, forkDisabled, inspectedTurnId, onInspectTurnDetails, conversationLookup, resolveConversationRef, onOpenConversationRef, currentProjectId } = props;
  return <WorkspaceImageLoaderContext.Provider value={loadWorkspaceImage}><TranscriptProvider instances={instances} workers={props.workers} loaders={loaders} onOpenTask={onOpenTask} onOpenRun={onOpenRun} onOpenApproval={onOpenApproval} onOpenQuestion={onOpenQuestion} onQuote={onQuote} onReuse={onReuse} draftActionsDisabled={draftActionsDisabled} onOpenFile={onOpenFile} fileActionsDisabled={fileActionsDisabled} onOpenMaterialComment={props.onOpenMaterialComment} onRetryTurn={onRetryTurn} retryDisabled={retryDisabled} onQueueCurrentNext={props.onQueueCurrentNext} currentNextDisabled={props.currentNextDisabled} isBookmarked={isBookmarked} onToggleBookmark={onToggleBookmark} onForkMessage={onForkMessage} forkDisabled={forkDisabled} inspectedTurnId={inspectedTurnId} onInspectTurnDetails={onInspectTurnDetails} conversationLookup={conversationLookup} resolveConversationRef={resolveConversationRef} onOpenConversationRef={onOpenConversationRef} currentProjectId={currentProjectId}><Entries {...props}/></TranscriptProvider></WorkspaceImageLoaderContext.Provider>;
}
export default memo(Transcript);

function Entries({ feed, scope, precomputedTranscript, instances, workers = NONE, reports = NONE, questions = NONE, questionHistory = NONE, describeWorker, canObserveRun, renderMessage, renderSummary, empty, onOpenTask, onOpenRun, onOpenQuestion, onOpenOutputs, loadWorkspaceImage }: TranscriptProps) {
  const key = scopeKey(scope);
  const answerMessages = useMemo(() => questionMessageIndex(questionHistory), [questionHistory]);
  const useDefaultMessages = !renderMessage;
  // `scope` may be a fresh object each render; it is compared through its stable key.
  const rawEntries = useMemo(
    () => precomputedTranscript ?? buildTranscript(scopeFeed(feed, scope), scope === 'main' ? reports : NONE),
    [precomputedTranscript, feed, reports, key],
  );
  const entries = useMemo<DisplayEntry[]>(() => {
    const visible = rawEntries.flatMap<TranscriptEntry>(entry => {
      if (entry.kind === 'message') {
        return isHiddenInternalRecoveryNoise(entry.message) ? [] : [entry];
      }
      if (entry.kind === 'turn') {
        const filteredItems = entry.items.filter(
          item => item.kind !== 'message' || !isHiddenInternalRecoveryNoise(item.message),
        );
        return [filteredItems.length === entry.items.length ? entry : { ...entry, items: filteredItems }];
      }
      return [entry];
    });
    const deduped = dedupeAdjacentLabStatus(
      visible,
      entry => entry.kind === 'message' && (!useDefaultMessages || !parseRoutineLabLifecycle(entry.message))
        ? entry.message
        : null,
    );
    if (!useDefaultMessages) return deduped;
    const grouped: DisplayEntry[] = [];
    for (const entry of deduped) {
      if (entry.kind === 'message' && parseRoutineLabLifecycle(entry.message)) {
        const prev = grouped.at(-1);
        const prevFirst = prev?.kind === 'lab_lifecycle' ? prev.messages[0] : null;
        if (
          prev?.kind === 'lab_lifecycle'
          && prevFirst
          && (prevFirst.task_id ?? null) === (entry.message.task_id ?? null)
          && (prevFirst.run_id ?? null) === (entry.message.run_id ?? null)
          && (prevFirst.instance_id ?? null) === (entry.message.instance_id ?? null)
        ) {
          prev.messages.push(entry.message);
        } else {
          grouped.push({
            kind: 'lab_lifecycle',
            key: `lab-lifecycle:${entry.message.id}`,
            messages: [entry.message],
          });
        }
        continue;
      }
      grouped.push(entry);
    }
    return grouped;
  }, [rawEntries, useDefaultMessages]);
  const isMainScope = scope === 'main';
  const messageContextRef = useRef({
    workers,
    instances,
    questions,
    questionHistory,
    answerMessages,
    onOpenTask,
    onOpenQuestion,
    onOpenOutputs,
    loadWorkspaceImage,
    isMainScope,
    runs: feed.runs,
  });
  messageContextRef.current = {
    workers,
    instances,
    questions,
    questionHistory,
    answerMessages,
    onOpenTask,
    onOpenQuestion,
    onOpenOutputs,
    loadWorkspaceImage,
    isMainScope,
    runs: feed.runs,
  };
  // Stable default renderer for turns that contain no routed `message` items, preserving memo(TurnBlock).
  const stableDefaultMessage = useCallback((record: FeedMessage) => {
    const ctx = messageContextRef.current;
    const exact = ctx.workers.find(item => item.task_id === record.task_id && (!record.run_id || item.run_id === record.run_id));
    const label = exact?.goal ?? ctx.workers.find(item => item.task_id === record.task_id)?.goal;
    const openTask = record.task_id && ctx.onOpenTask ? () => ctx.onOpenTask!(record.task_id!, record.run_id) : undefined;
    const answer = questionMessage(record, ctx.answerMessages);
    if (answer) return <QuestionMessageView message={record} source={answer} instances={ctx.instances} taskLabel={label} onOpenTask={openTask} onOpenQuestion={ctx.onOpenQuestion}/>;
    // In the main conversation the run card that follows the turn already names this dispatch and shows its state.
    // A zero-height anchor keeps the record reachable from the directory and from find-in-conversation.
    if (ctx.isMainScope && record.task_id && record.run_id && !messageRetirement(record) && ctx.runs[runKey(record.task_id, record.run_id)] && assignmentMessage(record)) return <span className="transcript-anchor" data-transcript-anchor={`message:${record.id}`}/>;
    if (parseRoutineLabLifecycle(record)) return <LabLifecycleRow messages={[record]} instances={ctx.instances}/>;
    const questionRecord: QuestionPromptState | undefined = record.kind === 'question'
      ? (ctx.questions.find(item => item.id === record.id) ?? ctx.questionHistory.find(item => item.id === record.id))
      : undefined;
    const question = ctx.onOpenQuestion ? questionRecord : undefined;
    const open = questionRecord && questionRecord.answer === null && !questionRecord.closed_reason;
    const status = questionRecord && nativeQuestionStatus(questionRecord);
    // An executor's question goes to the coordinator: one line here, with the option to answer for it.
    if (record.kind === 'question' && record.author === 'executor' && record.task_id) {
      const asker = ctx.instances.find(item => item.instance_id === record.instance_id); const name = asker?.label ?? '执行者';
      const parsedPrompt = questionPromptMessage(record);
      const text = questionRecord?.question ?? parsedPrompt?.question ?? (record.display_text ?? record.text).replace(/^提问：/, '');
      const answerable = question && (open || question.native) ? () => ctx.onOpenQuestion!(question.id) : undefined;
      const delivery = isDeliveryAlert(record) ? messageDeliveryLabel(record) : undefined;
      return <TaskLine icon={CircleHelp} label={`${name}的提问：${text}`} runtime={asker?.runtime} name={name} text={text} wrap anchorKey={`message:${record.id}`} tone={open ? 'attention' : undefined}
        notes={<>{delivery && <small className="warning">{delivery}</small>}{status && <small role="status">{status}</small>}</>}
        onMain={openTask ?? answerable ?? (() => undefined)} chevron={!!openTask}
        secondary={answerable ? { label: open ? '代答' : '查看答复状态', onClick: answerable, always: !!open } : undefined}/>;
    }
    if (record.kind === 'question') {
      const parsedPrompt = questionPromptMessage(record);
      const fallbackPrompt = !parsedPrompt && questionRecord ? {
        questionId: questionRecord.id,
        question: questionRecord.question,
        options: questionRecord.options ?? [],
        allowCustom: questionRecord.allow_custom ?? true,
        dependentWork: 'dependent_work' in questionRecord && typeof questionRecord.dependent_work === 'string'
          ? questionRecord.dependent_work
          : null,
        hasStructuredFields: true,
      } : null;
      const resolvedPrompt = parsedPrompt ?? fallbackPrompt;
      if (resolvedPrompt) {
        return <QuestionPromptCard message={record} prompt={resolvedPrompt} instances={ctx.instances} questionRecord={questionRecord} taskLabel={label} onOpenTask={openTask} onOpenQuestion={ctx.onOpenQuestion}/>;
      }
    }
    const view = <MessageView message={record} instances={ctx.instances} taskLabel={label} onOpenTask={openTask} onOpenOutputs={record.task_id && record.run_id && ctx.onOpenOutputs ? () => ctx.onOpenOutputs!(record.task_id!, record.run_id!) : undefined} loadWorkspaceImage={ctx.loadWorkspaceImage}/>;
    return question && (open || question.native) ? <div className="transcript-question">{view}{status && <p className="choice-help" role="status">{status}</p>}<button type="button" className="button secondary small" onClick={() => ctx.onOpenQuestion!(question.id)}>{open ? question.task_id ? '代答这个问题' : '回答这个问题' : '查看答复状态'}</button></div> : view;
  }, []);
  // Dynamic wrapper used only for turns that embed routed `message` items so question/run state stays live.
  const dynamicDefaultMessage = useCallback(
    (record: FeedMessage) => stableDefaultMessage(record),
    [stableDefaultMessage, workers, instances, questions, questionHistory, answerMessages, onOpenTask, onOpenQuestion, onOpenOutputs, loadWorkspaceImage, isMainScope, feed.runs],
  );
  const summary = useCallback((report: SummaryReport) => <SummaryReportView report={report} instances={instances} workers={workers} questions={questions} paused={false} disabled={false} onOpenQuestion={id => onOpenQuestion?.(id)} onOpenTask={id => onOpenTask?.(id)}/>, [instances, workers, questions, onOpenQuestion, onOpenTask]);
  const renderRecord = renderMessage ?? dynamicDefaultMessage;
  const renderStableTurnRecord = renderMessage ?? stableDefaultMessage;
  const renderReport = renderSummary ?? summary;
  const { live, latestCompleted } = useMemo(() => {
    let lastTurn = -1;
    let lastDone = -1;
    for (let index = 0; index < entries.length; index += 1) {
      const entry = entries[index];
      if (entry.kind !== 'turn') continue;
      lastTurn = index;
      if (!entry.turn.summary_only && !entry.report && entry.turn.state === 'completed') {
        lastDone = index;
      }
    }
    return { live: lastTurn, latestCompleted: lastDone };
  }, [entries]);
  const compactHeaderIndices = useMemo(() => {
    const compact = new Set<number>();
    if (!isMainScope) return compact;
    let prev: TurnView | null = null;
    for (let index = 0; index < entries.length; index++) {
      const entry = entries[index];
      if (entry.kind !== 'turn' || entry.turn.summary_only || entry.report) continue;
      const turn = entry.turn;
      if (
        prev
        && turn.role === 'coordinator'
        && prev.role === 'coordinator'
        && prev.instance_id === turn.instance_id
        && (prev.observed_model ?? null) === (turn.observed_model ?? null)
        && (prev.observed_effort ?? null) === (turn.observed_effort ?? null)
        && (prev.requested_effort ?? null) === (turn.requested_effort ?? null)
        && prev.revision === turn.revision
      ) {
        compact.add(index);
      }
      prev = turn;
    }
    return compact;
  }, [entries, isMainScope]);
  function run(entry: RunEntry) {
    const exact = workers.find(item => item.task_id === entry.task_id && item.run_id === entry.run_id);
    const pendingQuestion = questions.find(item => item.answer === null && !item.closed_reason && (
      questionHistory.some(record => record.id === item.id && record.task_id === entry.task_id && record.run_id === entry.run_id)
      || feed.messages[item.id]?.kind === 'question' && feed.messages[item.id].task_id === entry.task_id && feed.messages[item.id].run_id === entry.run_id
    ));
    return <RunReference run={entry} worker={exact} goal={workers.find(item => item.task_id === entry.task_id)?.current_goal} instance={instances.find(item => item.instance_id === entry.instance_id)}
      pendingQuestionId={pendingQuestion?.id} state={exact && describeWorker ? describeWorker(exact) : undefined} activityEnabled={canObserveRun?.(entry, exact)} onOpen={onOpenRun ? () => onOpenRun(entry.task_id, entry.run_id) : undefined}/>;
  }
  if (!entries.length) return <>{empty ?? null}</>;
  return <div className="transcript" data-scope={scope === 'main' ? 'main' : 'run'}>{entries.map((entry, index) => {
    switch (entry.kind) {
      // Only the newest turn of the main conversation can be retried: an older failure has been followed by other work.
      case 'turn': {
        const hasRoutedMessage = !renderMessage && entry.items.some(item => item.kind === 'message');
        return <TurnBlock key={entry.key} turn={entry.turn} items={entry.items} report={entry.report} live={index === live} retryable={index === live && isMainScope} compactHeader={compactHeaderIndices.has(index)} isLatestCompleted={index === latestCompleted} renderMessage={hasRoutedMessage ? renderRecord : renderStableTurnRecord} renderSummary={entry.report ? renderReport : undefined}/>;
      }
      case 'message': return <div className="transcript-entry" key={entry.key}>{renderRecord(entry.message)}</div>;
      case 'lab_lifecycle': return <div className="transcript-entry" key={entry.key}><LabLifecycleRow messages={entry.messages} instances={instances}/></div>;
      case 'legacy_tool': return <div className="transcript-entry" key={entry.key}><LegacyToolRow message={entry.message}/></div>;
      case 'activity': return <div className="transcript-entry" key={entry.key}><ActivityRow activity={entry.activity} turnState={null}/></div>;
      case 'summary': return <div className="transcript-entry" key={entry.key}>{renderReport(entry.report)}</div>;
      case 'run': return <div className="transcript-entry" key={entry.key} data-transcript-anchor={entry.key}>{run(entry.run)}</div>;
    }
  })}</div>;
}
