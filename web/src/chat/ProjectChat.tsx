import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from 'react';
import { ArrowLeft, ArrowUp, Bell, BellOff, ChartNoAxesGantt, ChevronRight, Download, FileJson, GitBranch, Info, Library, MessageCircle, Pause, Play, SlidersHorizontal, Square, Users, X } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId, subscribeRuntimeCatalogInvalidation, type AttemptObservation } from '../api';
import { Button, Callout, Modal, ModalFooter, Notice, ToastHost, publishToast } from '../ui';
import AgentSetup, { AuthorizationDialog } from './AgentSetup';
import AgentAvatar from './AgentAvatar';
import { createGenerationFence, type GenerationFence } from './attentionContract';
import ApprovalDialog from './ApprovalDialog';
import AgentRequestBubbleTray, { type PendingQuestion } from './AgentRequestBubbleTray';
import BtwSideQuestionCard, { isBareBtwCommand, parseBtwCommand, sideQuestionsToBtwExchanges, type BtwExchange } from './BtwSideQuestionCard';
import { SteeringTraceStrip, type SteeringTraceItem } from './SteeringChip';
import { usePaneShortcuts, type PaneShortcutTarget } from '../panes';
import CoordinatorHandoffRecovery from './CoordinatorHandoffRecovery';
import ChatComposer, { type ComposerIntent } from './ChatComposer';
import type { ComposerSlashCommands, SlashQuickCommandId } from './SlashCommandMenu';
import { exportConversationJson, exportConversationMarkdown } from './exportTranscript';
import {
  extractConversationIds,
  formatReferencedConversationsBlock,
  stripReferencedConversationsBlock,
  type ConversationRefCandidate,
} from './conversationRefs';
import { activeMentions, useMentionTeam, type ComposerTextEdit } from './mentions';
import { deriveConversationTitle, shouldAutoTitleConversation } from './autoConversationTitle';
import ComposerQueue from './ComposerQueue';
import { canReleaseDraft, completedAutoContinuation, interruptedQueueTurn, useComposerQueue, type QueuedDraft, type StashedComposerDraft } from './useComposerQueue';
import { modelSource, shortModelName } from './modelPreferences';
import { effectiveInstanceModel, modelDefault } from './runtimeModel';
import ResourcePicker from '../resources/ResourcePicker';
import { readResourceSnapshot } from '../resources/resourceReads';
import { useNativeMcpMode } from '../resources/useNativeMcpMode';
import { useNativeModels } from './nativeModels';
import { useNotifyWhenAway } from '../conversations/useAttentionNotices';
import type { ResourceSelection, ResourceSelectionResult, ResourceView } from '../resources/types';
import { insertResourceDraft } from './resourceDraft';
import ChatAgentPicker from './ChatAgentPicker';
import ChatModelPicker from './ChatModelPicker';
import UnifiedModelPopover from './UnifiedModelPopover';
import EffortPopover from './EffortPopover';
import { computeEffortAvailability, effortHeadlineLabel } from './effortHelpers';
import { controlsForModel, serviceTierDisplayLabel } from './runtimeControls';
import ComposerModePopover from './ComposerModePopover';
import CoordinatorWakeupSwitch from './CoordinatorWakeupSwitch';
import CoordinatorWakeupCard from './CoordinatorWakeupCard';
import ComposerSelectors, { ComposerContextIndicator, type ReadyRuntimeOption } from './ComposerSelectors';
import ComposerToolboxMenu, { type ComposerToolboxMaterials, type ToolboxBuiltinMcp, type ToolboxBuiltinOrLocalSelection, type ToolboxBuiltinSkill, type ToolboxLocalResource, type ToolboxMaterialItem } from './ComposerToolboxMenu';
import ConversationTeamDrawer from './ConversationTeamDrawer';
import SessionActionsMenu from './SessionActionsMenu';
import AgentInstallDialog from '../settings/AgentInstallDialog';
import ChatNotices from './ChatNotices';
import { chatReadiness } from './chatReadiness';
import { reportedBudgetLabel } from './ReportedBudget';
import { canQuickStart, chooseLead, quickStart, rememberLead } from './quickStart';
import TeamAutomatic from './TeamAutomatic';
import { turnsExhausted } from './usage';
import { ChatLayout, ConversationViewport, ConversationWelcome, useCollaborationSidebar, type ReadyAgentChip, type WorkspaceView } from './ChatLayout';
import ChatContextRail from './ChatContextRail';
import CollaborationPanel, { type CollaborationFilter } from './CollaborationPanel';
import CollaborationSummary from './CollaborationSummary';
import SummaryReportView from './SummaryReportView';
import CommandNotice from './CommandNotice';
import CoordinatorStart from './CoordinatorStart';
import CoordinatorStatus from './CoordinatorStatus';
import InstanceSourceDialog from './InstanceSourceDialog';
import QuestionDialog, { type QuestionAttachmentDraft } from './QuestionDialog';
import {
  buildNewConversationHandoffPayload,
  isSendAndNewConversationShortcut,
  type NewConversationHandoffPayload,
} from './sendAndNewConversation';
import type { NativeQuestionFormState } from './NativeQuestionFields';
import { hasQuestionDraft, useQuestionDrafts } from './useQuestionDrafts';
import type { ConfigurationSettingsRequest } from '../shell/useConfigurationReturn';
import RecoveryDialog, { RecoveryNotice } from './RecoveryDialog';
import RestartPrompt, { CoordinatorProcessLine, RestartResult, useRestartOutcome } from './RestartPrompt';
import SessionRecoveryDialog from './SessionRecoveryDialog';
import WorkerDetail from './WorkerDetail';
import ChatTaskDetail, { type ChatTaskTarget } from './ChatTaskDetail';
import { instanceRuntimeLabel, runtimeLabel } from './labels';
import { useCommand, useLatest } from './useCommand';
import { retryOnceOnProjectConflict } from './versionRetry';
import { useLabActivity, useLabServiceEnded } from '../labActivity';
import Transcript from './transcript/Transcript';
import TurnInfoCard from './TurnInfoCard';
import { motionReduced } from '../shell/motion';
import { buildTranscript, compareDecimal, feedIsActive, latestTurn, scopeFeed, type FeedState } from './feed/feedStore';
import { latestContext } from './contextUsage';
import { useProjectFeed } from './feed/useProjectFeed';
import { coordinatorFaultState, coordinatorStatus, workerState } from './workerState';
import RuntimeActivityNotice from './RuntimeActivityNotice';
import { canObserveCoordinator, canObserveWorker } from './runtimeActivity';
import type { ActivitySummary, RunActivity, TurnView } from './feed/types';
import type { AgentInstance, Approval, ApprovalWrite, ControlScope, ConversationSummary, Message, Project, ProjectSnapshot, RecoveryItem, ResolvedConversationRef, RuntimeOption, SummaryReport, TeamMember, WorkerCard } from './types';
import LineageNavStrip from './LineageNavStrip';
import { buildConversationLineage, formatForkSourceLabel, sanitizeForkSourceMessageId, type ConversationForkRequest } from './lineage';
import MaterialWorkspace from '../materials/MaterialWorkspace';
import RunOutputsDialog, { type RunOutputsTarget } from '../materials/RunOutputsDialog';
import type { MaterialReadingState } from '../materials/reading';
import MaterialShelf from '../materials/MaterialShelf';
import MaterialCommentInbox from './MaterialCommentInbox';
import type { MaterialRef, MaterialView, PublishedMaterial } from '../materials/types';
import ProjectProgress from '../progress/ProjectProgress';
import { actionableRecoveryItems, projectAttentionCount, unlistedCoordinatorRecovery } from '../progress/presentation';
const SharedMaterialWorkspace = lazy(() => import('../materials/SharedMaterialWorkspace'));
const MaterialDock = lazy(() => import('../materials/MaterialDock'));
const WorkspaceFileDock = lazy(() => import('../files/WorkspaceFileDock'));
const WorkspaceFileExplorer = lazy(() => import('../files/WorkspaceFileExplorer').then(mod => ({ default: mod.WorkspaceFileExplorer })));
const WorkspaceGitPanel = lazy(() => import('../files/WorkspaceGitPanel').then(mod => ({ default: mod.WorkspaceGitPanel })));
const DiagramStudio = lazy(() => import('../diagrams/DiagramStudio').then(mod => ({ default: mod.DiagramStudio })));
const DiagramListPanel = lazy(() => import('../diagrams/DiagramListPanel').then(mod => ({ default: mod.DiagramListPanel })));
const BrowserPanel = lazy(() => import('../browser/BrowserPanel').then(mod => ({ default: mod.BrowserPanel })));
const PANE_FALLBACK = <div className="route-suspense-fallback" aria-busy="true"/>;
import { conversationKey } from '../conversations/presentation';
import type { AgentConfigApi } from '../settings/api';
import { EvidenceContext } from '../evidence/context';
import { EvidenceDrafts, type DraftReferencesView } from '../evidence/EvidenceReferences';
import { isImageAttachment } from '../evidence/AttachmentPreviewCards';
import EvidenceSourceDialog from '../evidence/EvidenceSourceDialog';
import { trimmedDraftReferences, useDraftReferences, type DraftReferences } from '../evidence/useDraftReferences';
import type { MaterialEvidenceRef } from '../evidence/types';
import { appendMessageDraft } from './messageDraft';
import { bookmarkScopeKey, useConversationBookmarks } from './bookmarks';
import { useWorkspaceFiles } from '../files/useWorkspaceFiles';
import type { WorkspaceFileMatch, WorkspaceFileTarget } from '../files/types';
import { useFileMentionSearch } from '../files/useFileMentionSearch';
import { recordStoredRecentFile } from '../search/CommandPalette';
import type { ProjectSearchNavigation } from '../search/types';
import DraftSyncNotice from '../drafts/DraftSyncNotice';
import { useConversationDraft } from '../drafts/ComposerDrafts';
import { useDraftReady } from '../drafts/store';
import { CONTEXT_PANEL_COMMAND } from '../search/commands';
import type { DiagramReferencePayload } from '../diagrams/types';
import type { BrowserAttachment } from '../browser/types';
import { DESKTOP_DROP_FILES, registerDesktopDropContext, type DesktopDropFilesResult } from '../shell/desktopDrop';
import { syncDesktopShellMetrics } from '../shell/desktopBridge';
import { publishStatusBarMetrics, type GitStatusSnapshot } from '../shell/statusBarContext';
import { getServiceStreamStatus, subscribeServiceEvent, subscribeServiceStreamStatus } from '../events/serviceEventStream';

export { coordinatorStatus, workerState } from './workerState';

const NO_REPORTS: SummaryReport[] = [];
const RUNTIME_CACHE_TTL_MS = 30_000;
const MAX_WORKSPACE_IMAGE_CACHE = 48;
export const SNAPSHOT_ACTIVE_POLL_MS = 3_000;
export const SNAPSHOT_IDLE_SSE_POLL_MS = 15_000;
export const SNAPSHOT_LIVE_FALLBACK_POLL_MS = 30_000;
export const SNAPSHOT_MAX_BACKOFF_MS = 30_000;
export const INSTANCES_REFRESH_INTERVAL_MS = 30_000;
const SERVICE_EVENT_DEBOUNCE_MS = 150;
const BTW_FALLBACK_POLL_MS = 4_000;
let runtimeCatalogCache: { token: string; fetchedAt: number; items: RuntimeOption[] } | null = null;

/** Bounded exponential backoff for snapshot polling: 3s, 6s, 12s, 24s, then 30s. */
export function snapshotBackoffDelay(consecutiveFailures: number): number {
  return Math.min(SNAPSHOT_MAX_BACKOFF_MS, SNAPSHOT_ACTIVE_POLL_MS * 2 ** Math.max(0, consecutiveFailures - 1));
}

function isConversationActiveForPolling(
  snapshot: ProjectSnapshot,
  cards: readonly WorkerCard[],
  feedState: FeedState,
  askingBtw: boolean,
): boolean {
  if (askingBtw) return true;
  if (snapshot.status === 'running') return true;
  const procState = snapshot.coordinator_process?.state;
  if (procState === 'starting' || procState === 'running' || procState === 'restarting' || procState === 'stopping') {
    return true;
  }
  if (snapshot.coordinator_retry || snapshot.coordinator_native_retry || snapshot.coordinator_queue_reason) {
    return true;
  }
  if (snapshot.stoppable_scopes.length > 0) return true;
  if (snapshot.pending_approvals.length > 0) return true;
  if (snapshot.pending_questions.some(item => item.answer === null && !item.closed_reason)) return true;
  if (feedIsActive(feedState)) return true;
  if (cards.some(card => (
    card.turn_state === 'writing'
    || card.turn_state === 'accepted'
    || card.turn_state === 'running'
    || Boolean(card.auto_retry || card.native_retry || card.stop_state)
    || (!card.exit && !card.withdrawal && (card.status === 'running' || card.status === 'pending_execution'))
  ))) {
    return true;
  }
  return false;
}

const instanceFingerprintCache = new WeakMap<AgentInstance, string>();
function agentInstanceFingerprint(item: AgentInstance): string {
  const cached = instanceFingerprintCache.get(item);
  if (cached !== undefined) return cached;
  const fp = JSON.stringify([
    item.instance_id,
    item.version,
    item.label,
    item.runtime,
    item.runtime_label ?? null,
    item.model,
    item.configured_model ?? null,
    item.reasoning_effort ?? null,
    item.service_tier ?? null,
    item.fast_mode ?? null,
    item.ultracode ?? null,
    item.instructions ?? null,
    item.roles,
    item.availability,
    item.detail,
  ]);
  instanceFingerprintCache.set(item, fp);
  return fp;
}

function mergeInstancesStable(current: AgentInstance[], incoming: AgentInstance[]): AgentInstance[] {
  const byId = new Map(current.map(item => [item.instance_id, item]));
  let changed = current.length !== incoming.length;
  const next = incoming.map((instance, index) => {
    const saved = byId.get(instance.instance_id);
    const chosen = saved && BigInt(saved.version) > BigInt(instance.version) ? saved : instance;
    const prev = current[index];
    if (
      prev
      && prev.instance_id === chosen.instance_id
      && (prev === chosen || agentInstanceFingerprint(prev) === agentInstanceFingerprint(chosen))
    ) {
      return prev;
    }
    changed = true;
    return chosen;
  });
  return changed ? next : current;
}

function sameStringList(left?: readonly string[] | null, right?: readonly string[] | null): boolean {
  if (left === right) return true;
  if (!left || !right || left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    if (left[i] !== right[i]) return false;
  }
  return true;
}

function sameWorkerCard(left: WorkerCard, right: WorkerCard): boolean {
  if (left === right) return true;
  return (
    left.task_id === right.task_id
    && left.run_id === right.run_id
    && left.task_version === right.task_version
    && left.instance_id === right.instance_id
    && left.label === right.label
    && left.goal === right.goal
    && left.current_goal === right.current_goal
    && left.revision === right.revision
    && left.current_revision === right.current_revision
    && left.status === right.status
    && left.control === right.control
    && left.delivered === right.delivered
    && left.started === right.started
    && left.exit === right.exit
    && left.turn_state === right.turn_state
    && left.submitted === right.submitted
    && left.summary === right.summary
    && left.pending_question === right.pending_question
    && left.material_count === right.material_count
    && left.submission_id === right.submission_id
    && left.submission_revision === right.submission_revision
    && left.submission_outcome === right.submission_outcome
    && left.coordinator_id === right.coordinator_id
    && left.queue_reason === right.queue_reason
    && left.session_parked === right.session_parked
    && left.review_policy === right.review_policy
    && left.current_turn_target?.turn_id === right.current_turn_target?.turn_id
    && left.withdrawal?.reason === right.withdrawal?.reason
    && left.auto_retry?.attempt === right.auto_retry?.attempt
    && left.auto_retry?.due_ms === right.auto_retry?.due_ms
    && left.auto_retry?.sent === right.auto_retry?.sent
    && left.auto_retry?.held === right.auto_retry?.held
    && left.native_retry?.attempt === right.native_retry?.attempt
    && left.native_retry?.phase === right.native_retry?.phase
    && left.native_retry?.wait_ms === right.native_retry?.wait_ms
    && left.startup_failure?.attempt_id === right.startup_failure?.attempt_id
    && left.startup_failure?.code === right.startup_failure?.code
    && left.startup_failure?.error?.category === right.startup_failure?.error?.category
    && left.startup_failure?.error?.code === right.startup_failure?.error?.code
    && left.stop_state?.state === right.stop_state?.state
    && left.stop_state?.turn_id === right.stop_state?.turn_id
    && left.result_return?.submission_id === right.result_return?.submission_id
    && left.result_return?.delivery === right.result_return?.delivery
    && left.result_return?.turn_id === right.result_return?.turn_id
    && left.stage?.stage === right.stage?.stage
    && left.stage?.waiting_on === right.stage?.waiting_on
    && left.stage?.attempts === right.stage?.attempts
    && left.stage?.retries_left === right.stage?.retries_left
    && left.stage?.last_activity_ms === right.stage?.last_activity_ms
    && left.stage?.reason === right.stage?.reason
    && left.stage?.question === right.stage?.question
    && left.resource_routing?.mode === right.resource_routing?.mode
    && left.resource_routing?.skill_count === right.resource_routing?.skill_count
    && left.resource_routing?.injected_count === right.resource_routing?.injected_count
    && left.resource_routing?.deferred_count === right.resource_routing?.deferred_count
    && left.resource_routing?.failed_count === right.resource_routing?.failed_count
    && left.resource_routing?.mcp_count === right.resource_routing?.mcp_count
    && left.resource_routing?.mcp_used_count === right.resource_routing?.mcp_used_count
    && left.resource_routing?.skill_read_count === right.resource_routing?.skill_read_count
    && left.resource_routing?.has_notice === right.resource_routing?.has_notice
    && sameStringList(left.artifacts, right.artifacts)
    && sameStringList(left.checks, right.checks)
    && sameStringList(left.remaining_work, right.remaining_work)
    && sameStringList(left.stage?.open_dependencies, right.stage?.open_dependencies)
  );
}

function mergeWorkersStable(current: WorkerCard[], incoming: WorkerCard[]): WorkerCard[] {
  let changed = current.length !== incoming.length;
  const next = incoming.map((card, index) => {
    const prev = current[index];
    if (prev && sameWorkerCard(prev, card)) {
      return prev;
    }
    changed = true;
    return card;
  });
  return changed ? next : current;
}

function sameSideQuestions(
  left?: ProjectSnapshot['side_questions'],
  right?: ProjectSnapshot['side_questions'],
): boolean {
  if (left === right) return true;
  const a = left ?? [];
  const b = right ?? [];
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (
      a[i].id !== b[i].id
      || a[i].command_id !== b[i].command_id
      || a[i].status !== b[i].status
      || a[i].answer !== b[i].answer
      || a[i].error !== b[i].error
    ) {
      return false;
    }
  }
  return true;
}

function sameSummaryReports(
  left?: ProjectSnapshot['summary_reports'],
  right?: ProjectSnapshot['summary_reports'],
): boolean {
  if (left === right) return true;
  const a = left ?? [];
  const b = right ?? [];
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (
      a[i].turn_id !== b[i].turn_id
      || a[i].sequence !== b[i].sequence
      || a[i].status !== b[i].status
      || a[i].summary !== b[i].summary
      || a[i].detail !== b[i].detail
      || a[i].decisions.length !== b[i].decisions.length
    ) {
      return false;
    }
    for (let j = 0; j < a[i].decisions.length; j += 1) {
      if (
        a[i].decisions[j].id !== b[i].decisions[j].id
        || a[i].decisions[j].state !== b[i].decisions[j].state
        || a[i].decisions[j].detail !== b[i].decisions[j].detail
      ) {
        return false;
      }
    }
  }
  return true;
}

function sameInstanceRestarts(
  left?: ProjectSnapshot['instance_restarts'],
  right?: ProjectSnapshot['instance_restarts'],
): boolean {
  if (left === right) return true;
  const a = left ?? [];
  const b = right ?? [];
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (
      a[i].instance_id !== b[i].instance_id
      || a[i].pending?.revision !== b[i].pending?.revision
      || a[i].pending?.restartable !== b[i].pending?.restartable
      || a[i].pending?.launch_blocked !== b[i].pending?.launch_blocked
      || a[i].request?.command_id !== b[i].request?.command_id
      || a[i].request?.state !== b[i].request?.state
    ) {
      return false;
    }
  }
  return true;
}

/** Lightweight structural check used only when `prev.version === next.version` to detect runtime projections without JSON.stringify. */
function sameProjectSnapshot(left: ProjectSnapshot, right: ProjectSnapshot): boolean {
  if (left === right) return true;
  if (
    left.version !== right.version
    || left.project_id !== right.project_id
    || left.conversation_id !== right.conversation_id
    || left.conversation_name !== right.conversation_name
    || left.name !== right.name
    || left.status !== right.status
    || left.mode !== right.mode
    || left.open_material_comments !== right.open_material_comments
    || left.handoff_pending !== right.handoff_pending
    || left.coordinator_lock_reason !== right.coordinator_lock_reason
    || left.roster_lock_reason !== right.roster_lock_reason
    || left.coordinator_queue_reason !== right.coordinator_queue_reason
    || left.coordinator_runtime !== right.coordinator_runtime
    || left.coordinator_label !== right.coordinator_label
    || left.coordinator?.instance_id !== right.coordinator?.instance_id
    || left.coordinator?.session_id !== right.coordinator?.session_id
    || left.coordinator?.native_session_id !== right.coordinator?.native_session_id
    || left.coordinator?.resume_command !== right.coordinator?.resume_command
    || left.coordinator_process?.state !== right.coordinator_process?.state
    || left.coordinator_process?.reason !== right.coordinator_process?.reason
    || left.coordinator_process?.session_id !== right.coordinator_process?.session_id
    || left.coordinator_process?.native_confirmed !== right.coordinator_process?.native_confirmed
    || left.coordinator_process?.native_session_id !== right.coordinator_process?.native_session_id
    || left.coordinator_process?.resume_command !== right.coordinator_process?.resume_command
    || left.coordinator_retry?.attempt !== right.coordinator_retry?.attempt
    || left.coordinator_retry?.phase !== right.coordinator_retry?.phase
    || left.coordinator_retry?.waiting_ms !== right.coordinator_retry?.waiting_ms
    || left.coordinator_native_retry?.attempt !== right.coordinator_native_retry?.attempt
    || left.coordinator_native_retry?.phase !== right.coordinator_native_retry?.phase
    || left.current_turn_target?.turn_id !== right.current_turn_target?.turn_id
    || left.recovery?.session_id !== right.recovery?.session_id
    || left.recovery?.reason !== right.recovery?.reason
    || left.recovery?.available !== right.recovery?.available
    || left.authorization.native_config !== right.authorization.native_config
    || left.authorization.model_calls !== right.authorization.model_calls
    || left.authorization.max_turns !== right.authorization.max_turns
    || left.authorization.used_turns !== right.authorization.used_turns
    || left.reported_budget?.reported_tokens !== right.reported_budget?.reported_tokens
    || left.reported_budget?.reported_cost_usd !== right.reported_budget?.reported_cost_usd
    || (left.reported_budget?.blockers.length ?? 0) !== (right.reported_budget?.blockers.length ?? 0)
    || left.side_question?.supported !== right.side_question?.supported
    || left.side_question?.available !== right.side_question?.available
    || left.side_question?.reason !== right.side_question?.reason
    || left.coordinator_context?.compaction !== right.coordinator_context?.compaction
    || left.coordinator_context?.compaction_reason !== right.coordinator_context?.compaction_reason
    || left.pending_approvals.length !== right.pending_approvals.length
    || left.pending_questions.length !== right.pending_questions.length
    || left.question_history.length !== right.question_history.length
    || left.recovery_items.length !== right.recovery_items.length
    || left.stoppable_scopes.length !== right.stoppable_scopes.length
    || (left.write_scope_warnings?.length ?? 0) !== (right.write_scope_warnings?.length ?? 0)
    || !sameStringList(left.executor_ids, right.executor_ids)
    || !sameStringList(left.available_actions, right.available_actions)
    || !sameSideQuestions(left.side_questions, right.side_questions)
    || !sameSummaryReports(left.summary_reports, right.summary_reports)
    || !sameInstanceRestarts(left.instance_restarts, right.instance_restarts)
  ) {
    return false;
  }
  for (let i = 0; i < left.pending_approvals.length; i += 1) {
    if (
      left.pending_approvals[i].id !== right.pending_approvals[i].id
      || left.pending_approvals[i].recorded_decision !== right.pending_approvals[i].recorded_decision
    ) {
      return false;
    }
  }
  for (let i = 0; i < left.pending_questions.length; i += 1) {
    if (
      left.pending_questions[i].id !== right.pending_questions[i].id
      || left.pending_questions[i].answer !== right.pending_questions[i].answer
      || left.pending_questions[i].closed_reason !== right.pending_questions[i].closed_reason
      || left.pending_questions[i].native?.response_delivery !== right.pending_questions[i].native?.response_delivery
    ) {
      return false;
    }
  }
  for (let i = 0; i < left.stoppable_scopes.length; i += 1) {
    if (left.stoppable_scopes[i].kind !== right.stoppable_scopes[i].kind) return false;
  }
  return true;
}

/** Clears the cached Agent runtime catalog so the next read fetches fresh local detection facts. */
export function invalidateRuntimeCatalogCache(): void {
  runtimeCatalogCache = null;
}

subscribeRuntimeCatalogInvalidation(invalidateRuntimeCatalogCache);

const ACTIVE_TOOL_STATUSES = new Set<string>(['pending', 'started', 'output_only', 'awaiting_approval']);
const ACTIVE_TURN_STATES = new Set<string>(['planned', 'writing', 'accepted', 'running']);
const QUIET_HEADER_STATES = new Set<string>([
  '正在发送…',
  '正在投递原生输入',
  '输入已保存 · 等待原生确认',
  '原生已确认输入 · 等待回复',
  '已送达，等待原生开始',
  '已送达待开始',
  '等待投递',
  '正在生成回复',
  '执行中',
]);
const WRITE_TOOL_RE = /(?:write|edit|patch|create|delete|remove|rename|replace|notebook_edit|str_replace|apply_patch)/i;
const READ_TOOL_RE = /(?:read|view|open|cat|grep|glob|find|list|ls|inspect)/i;
const PATH_FIELD_RE = /(?:^|[_\s-])(?:path|file|file_path|filepath|target|target_file|filename|paths)(?:$|[_\s-])|路径|文件/i;

function normalizeWorkspaceActivityPath(rawPath: string, workspaceRoot: string): string | null {
  const trimmed = rawPath.trim().replace(/^["'`]+|["'`]+$/g, '');
  if (!trimmed || trimmed.includes('\0') || trimmed.includes('\n')) return null;
  let normalized = trimmed.replace(/\\/g, '/');
  const root = workspaceRoot.trim().replace(/\\/g, '/').replace(/\/+$/, '');
  if (root) {
    const isWindows = /^[a-zA-Z]:\//.test(root) || root.startsWith('//');
    const candidateLower = isWindows ? normalized.toLowerCase() : normalized;
    const rootLower = isWindows ? root.toLowerCase() : root;
    if (candidateLower === rootLower) return null;
    if (candidateLower.startsWith(`${rootLower}/`)) {
      normalized = normalized.slice(root.length + 1);
    }
  }
  normalized = normalized.replace(/^\.\//, '').replace(/\/+$/, '');
  if (!normalized || normalized.startsWith('/') || normalized.startsWith('..') || /^[a-zA-Z]:\//.test(normalized)) {
    return null;
  }
  if (normalized.split('/').some(seg => seg === '..')) return null;
  return normalized;
}

function collectActivityFilePaths(
  activity: ActivitySummary,
  workspaceRoot: string,
  target: Map<string, 'read' | 'write'>,
): void {
  if (!ACTIVE_TOOL_STATUSES.has(activity.status)) return;
  const mode: 'read' | 'write' | null =
    activity.kind === 'file_change' || WRITE_TOOL_RE.test(activity.tool_name)
      ? 'write'
      : activity.kind === 'read' || activity.kind === 'search' || READ_TOOL_RE.test(activity.tool_name)
        ? 'read'
        : null;
  if (!mode) return;

  const recordPath = (raw: string | null | undefined) => {
    if (!raw) return;
    const rel = normalizeWorkspaceActivityPath(raw, workspaceRoot);
    if (!rel) return;
    if (mode === 'write' || !target.has(rel)) {
      target.set(rel, mode);
    }
  };

  for (const file of activity.files) {
    if (!file.hidden && file.path) recordPath(file.path);
  }
  for (const field of activity.input) {
    if (field.hidden || !field.value || !PATH_FIELD_RE.test(field.label)) continue;
    recordPath(field.value);
  }
}

type InspectorView = 'progress' | 'usage' | 'shared' | 'task' | 'worker' | 'outputs';
type SlashResourceState = {
  owner: string;
  status: 'idle' | 'loading' | 'ready' | 'error';
  items: ResourceView[] | null;
  builtinSkills: ToolboxBuiltinSkill[];
  builtinMcps: ToolboxBuiltinMcp[];
  localResources: ToolboxLocalResource[];
};
type ToolboxMaterialsState = {
  owner: string;
  status: 'idle' | 'loading' | 'ready' | 'error';
  items: ToolboxMaterialItem[];
  publishedItems: ToolboxMaterialItem[];
  rawById: Record<string, MaterialView>;
  fetchedAt: number;
  error?: string;
};

function toolboxMaterialKind(material: MaterialView): ToolboxMaterialItem['kind'] {
  if (material.kind === 'markdown') return 'markdown';
  if (material.content.preview === 'text') return 'text';
  if (material.content.preview === 'image') return 'image';
  if (material.content.preview === 'pdf') return 'pdf';
  if (material.content.preview === 'link') return '链接';
  return 'binary';
}

function toToolboxMaterialItem(material: MaterialView): ToolboxMaterialItem {
  return {
    id: material.material_id,
    version: Number(material.version) || 1,
    title: material.title,
    kind: toolboxMaterialKind(material),
    subtitle: material.content.source_path ?? material.content.file_name ?? (material.category || undefined),
  };
}

function toToolboxPublishedItem(publication: PublishedMaterial): ToolboxMaterialItem {
  return {
    id: publication.publication_id,
    version: Number(publication.material.version) || 1,
    title: publication.material.title,
    kind: toolboxMaterialKind(publication.material),
    subtitle: publication.material.category || undefined,
    published: true,
    sourceConversationName: publication.source_conversation_name,
  };
}

/**
 * Project main page: owns the snapshot polling, the conversation feed, the commands (send, answer, control) and
 * which dialog is open. Presentation lives in ChatLayout, ChatNotices, CollaborationPanel, Transcript and the
 * dialogs; this component only wires facts and guarded actions to them.
 */
export default function ProjectChat({ api, initialProject, connected: serviceConnected, interactionLocked = false, draft: draftProp, onDraft: onDraftProp, onSnapshot, onFailure, onConnected, onTaskManagement, onNavigationLock, visible = true, pinnedMaterial, onPinnedMaterial, materialReading, pinnedMaterials, materialReadings, onClosePinnedMaterial, attentionRequest, configApi, draftFocusRequest = 0, onConfigureChannels, onResumeConfiguration, onOpenGlobalTeamSettings, searchNavigation, navigationControl, gitStatus, gitFileStatuses, fileSearchRequest = 0, onCreateConversation, projectConversations, onSelectConversation, onForkConversation, availableConversations, conversationRefLookup, onResolveConversationRef, onOpenConversationRef }: {
  api: ApiClient; initialProject: ProjectSnapshot; connected: boolean; draft?: string; onDraft?: (text: string, expected?: string) => void;
  onSnapshot: (project: ProjectSnapshot) => void; onFailure: (error: ApiError) => void; onConnected: () => void;
  onTaskManagement: (taskId?: string, runId?: string) => void; onNavigationLock: (locked: boolean) => void; visible?: boolean; interactionLocked?: boolean; draftFocusRequest?: number;
  pinnedMaterial?: MaterialRef; onPinnedMaterial?: (ref: MaterialRef | null) => void;
  materialReading?: MaterialReadingState;
  pinnedMaterials?: MaterialRef[]; materialReadings?: Record<string, MaterialReadingState>; onClosePinnedMaterial?: (ref: MaterialRef) => void;
  attentionRequest?: { id: number; kind: 'questions' | 'approvals' | 'recoveries' | 'all' };
  configApi?: AgentConfigApi;
  onConfigureChannels?: (request: ConfigurationSettingsRequest) => void;
  onResumeConfiguration?: () => void;
  onOpenGlobalTeamSettings?: () => void;
  searchNavigation?: ProjectSearchNavigation;
  navigationControl?: ReactNode;
  gitStatus?: GitStatusSnapshot | null;
  gitFileStatuses?: ReadonlyMap<string, string>;
  fileSearchRequest?: number;
  onCreateConversation?: (handoff?: NewConversationHandoffPayload) => void;
  projectConversations?: readonly ConversationSummary[];
  onSelectConversation?: (conversationId: string) => void;
  onForkConversation?: (request?: ConversationForkRequest) => void;
  availableConversations?: readonly ConversationRefCandidate[];
  conversationRefLookup?: (conversationId: string) => ConversationRefCandidate | null;
  onResolveConversationRef?: (conversationId: string) => Promise<ResolvedConversationRef | null>;
  onOpenConversationRef?: (projectId: string, conversationId: string) => void;
}) {
  const active = useLabActivity(); const activeRef = useLatest(active); const serviceEnded = useLabServiceEnded();
  const [storeMainDraft, setStoreMainDraft] = useConversationDraft(conversationKey(initialProject));
  const mainDraft = draftProp !== undefined ? draftProp : storeMainDraft;
  const onMainDraft = onDraftProp ?? setStoreMainDraft;
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const onMainDraftRef = useLatest(onMainDraft);
  const liveMainDraftRef = useRef(mainDraft);
  liveMainDraftRef.current = mainDraft;
  const [contextRailOpen, setContextRailOpen] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem('prismlab:context-rail-open') !== 'false';
    } catch {
      return true;
    }
  });
  const toggleContextRail = useCallback(() => {
    setContextRailOpen(prev => {
      const next = !prev;
      try {
        window.localStorage.setItem('prismlab:context-rail-open', String(next));
      } catch {
        // Ignore storage restriction
      }
      return next;
    });
  }, []);
  const [project, setProject] = useState(initialProject);
  useEffect(() => {
    setProject(current =>
      current.project_id === initialProject.project_id
      && current.conversation_id === initialProject.conversation_id
      && current.conversation_name !== initialProject.conversation_name
        ? { ...current, conversation_name: initialProject.conversation_name }
        : current,
    );
  }, [initialProject.project_id, initialProject.conversation_id, initialProject.conversation_name]);
  const projectRef = useLatest(project);
  const latestSnapshotForPollRef = useRef(project);
  latestSnapshotForPollRef.current = project;
  const apiRef = useLatest(api);
  const onConnectedRef = useLatest(onConnected);
  const onFailureRef = useLatest(onFailure);
  const initialMatchesApi = !api.conversationId || api.conversationId === initialProject.conversation_id;
  const [readyApi, setReadyApi] = useState<ApiClient | null>(() => (initialMatchesApi ? api : null));
  const [instancesLoaded, setInstancesLoaded] = useState(false);
  const instancesLoadedRef = useRef(false);
  const lastInstancesFetchAtRef = useRef(0);
  const lastProjectVersionRef = useRef(initialProject.version);
  const initialSnapshotUsedRef = useRef(false);
  const consecutiveFailuresRef = useRef(0);
  const authBlockedApiRef = useRef<ApiClient | null>(null);
  const lastSnapshotSuccessAtRef = useRef(0);
  const pollTimerRef = useRef<number | undefined>(undefined);
  const pollTimerDelayRef = useRef<number | null>(null);
  const schedulePollRef = useRef<() => void>(() => undefined);
  const wakeOnInvalidateRef = useRef<() => void>(() => undefined);
  const askingBtwForPollRef = useRef(false);
  const clearPollTimer = useCallback(() => {
    if (pollTimerRef.current !== undefined) {
      window.clearTimeout(pollTimerRef.current);
      pollTimerRef.current = undefined;
    }
    pollTimerDelayRef.current = null;
  }, []);
  const connectionReady = serviceConnected && readyApi === api;
  // Opening another team freezes this one's actions until success or an exact retry resolves the transition.
  const connected = connectionReady && !interactionLocked;
  // Shown as a small mark on the composer: MCP servers are loaded on demand unless the user chose otherwise.
  const nativeMcp = useNativeMcpMode(api, connected);
  // The @ menu names members of this conversation's current team; the service checks the team again on send.
  const mentionTeam = useMentionTeam(api, project, connected);
  const fileMentions = useFileMentionSearch(api, project.project_id, connected);
  // Names a retry left out because they no longer resolve in the team.
  const [retryNotice, setRetryNotice] = useState('');
  const notify = useNotifyWhenAway();
  const snapshotFence = useRef<GenerationFence>(createGenerationFence());
  const switchFence = useRef<GenerationFence>(createGenerationFence());
  const observationFence = useRef<GenerationFence>(createGenerationFence());
  const [instances, setInstances] = useState<AgentInstance[]>([]);
  const [workers, setWorkers] = useState<WorkerCard[]>([]); const readFlight = useRef<Promise<void> | null>(null);
  const latestWorkersForPollRef = useRef<WorkerCard[]>(workers);
  latestWorkersForPollRef.current = workers;
  const [refreshError, setRefreshError] = useState('');
  const [runtimeOptions, setRuntimeOptions] = useState<RuntimeOption[]>(() =>
    runtimeCatalogCache && runtimeCatalogCache.token === api.token ? runtimeCatalogCache.items : [],
  );
  const [runtimeCatalogVersion, setRuntimeCatalogVersion] = useState(0);
  useEffect(() => subscribeRuntimeCatalogInvalidation(() => {
    setRuntimeCatalogVersion(version => version + 1);
  }), []);
  useEffect(() => {
    if (!active || !serviceConnected || !visible) return;
    const cached = runtimeCatalogCache;
    if (cached && cached.token === api.token && Date.now() - cached.fetchedAt < RUNTIME_CACHE_TTL_MS) {
      setRuntimeOptions(cached.items);
      return;
    }
    let live = true;
    void api.agentRuntimes()
      .then(catalog => {
        runtimeCatalogCache = { token: api.token, fetchedAt: Date.now(), items: catalog.items };
        if (live) setRuntimeOptions(catalog.items);
      })
      .catch(() => undefined);
    return () => { live = false; };
  }, [api, active, serviceConnected, visible, runtimeCatalogVersion]);
  // Conversation records come from the incremental feed (API.md §7); snapshot, instances and workers stay separate reads.
  const handleFeedFailure = useCallback((error: ApiError) => {
    if (error.status === 401) {
      authBlockedApiRef.current = apiRef.current;
      clearPollTimer();
    }
    onFailureRef.current(error);
  }, [apiRef, clearPollTimer, onFailureRef]);
  const handleFeedInvalidate = useCallback(() => {
    wakeOnInvalidateRef.current();
  }, []);
  const feed = useProjectFeed({
    source: api,
    projectId: initialProject.project_id,
    scope: 'main',
    enabled: active && visible,
    onFailure: handleFeedFailure,
    onInvalidate: handleFeedInvalidate,
  });
  const feedRefresh = feed.refresh;
  const feedRetry = feed.retry;
  const feedErrorRef = useLatest(feed.error);
  const feedStateRef = useLatest(feed.feed);
  const feedStreamLiveRef = useLatest(feed.streamStatus === 'live');
  const [refreshingSnapshot, setRefreshingSnapshot] = useState(false);
  const initializing = serviceConnected && readyApi !== api && !refreshError;
  const collaboration = useCollaborationSidebar(!!pinnedMaterial);
  const files = useWorkspaceFiles(conversationKey(initialProject));
  const queueDraftReady = useDraftReady(conversationKey(initialProject), 'queue');
  const questionDraftReady = useDraftReady(conversationKey(initialProject), 'questions');
  const draftTouchedRef = useRef(false);
  useEffect(() => {
    draftTouchedRef.current = false;
  }, [initialProject.project_id, initialProject.conversation_id]);
  useEffect(() => {
    initialSnapshotUsedRef.current = false;
  }, [api]);
  const [setup, setSetup] = useState(false); const [authorization, setAuthorization] = useState(false); const [recovery, setRecovery] = useState(false);
  const [conversationTeamOpen, setConversationTeamOpen] = useState(false);
  const [teamScope, setTeamScope] = useState<'global' | 'custom'>('global');
  useEffect(() => {
    if (!connected || !project.project_id) return;
    let live = true;
    void api.conversationTeamPreferences(project.project_id)
      .then(view => {
        if (live) setTeamScope(view.scope === 'custom' ? 'custom' : 'global');
      })
      .catch(() => {
        if (live) setTeamScope('global');
      });
    return () => { live = false; };
  }, [api, connected, project.project_id, project.conversation_id]);
  const [inspectorView, setInspectorView] = useState<InspectorView | null>(null);
  const inspectorHistory = useRef<InspectorView[]>([]);
  const inspectorOpenedFromSidebar = useRef(false);
  const [sidebarOpener, setSidebarOpener] = useState<HTMLElement | null>(null);
  const [teamSection, setTeamSection] = useState<{ id: number; section: 'team' | 'mode' }>({ id: 0, section: 'team' });
  const [contextPending, setContextPending] = useState<Record<string, boolean>>({});
  const pendingCallbacks = useMemo(() => Object.fromEntries(['team', 'usage', 'shared', 'task', 'worker', 'outputs', 'material'].map(kind => [kind, (pending: boolean) => setContextPending(current => current[kind] === pending ? current : { ...current, [kind]: pending })])) as Record<string, (pending: boolean) => void>, []);
  const contextLocked = Object.values(contextPending).some(Boolean);
  const [configurationFlow, setConfigurationFlow] = useState<'start' | 'team' | 'source' | 'worker' | 'task' | null>(null);
  // The retained owner releases its navigation lock only for its own explicit trip to channel settings.
  const contextNavigationLocked = Object.entries(contextPending).some(([owner, pending]) => pending && owner !== configurationFlow);
  const [configurationError, setConfigurationError] = useState<string>();
  function configureChannels(flow: 'start' | 'team' | 'source', instance: AgentInstance) {
    if (!onConfigureChannels) return;
    setConfigurationError(undefined); setConfigurationFlow(flow);
    onConfigureChannels({ label: instance.label, runtime: instance.runtime, onReturn: error => { setConfigurationFlow(null); setConfigurationError(error); } });
  }
  function configureWorkerChannels(request: ConfigurationSettingsRequest) {
    if (!onConfigureChannels) return;
    setConfigurationFlow('worker');
    onConfigureChannels({ ...request, onReturn: error => { setConfigurationFlow(null); request.onReturn(error); } });
  }
  function configureTaskChannels(request: ConfigurationSettingsRequest) {
    if (!onConfigureChannels) return;
    setConfigurationFlow('task');
    onConfigureChannels({ ...request, onReturn: error => { setConfigurationFlow(null); request.onReturn(error); } });
  }
  // Configuration entries resume the retained form before opening another draft.
  function openConfiguration(open: () => void) {
    if (configurationFlow && onResumeConfiguration) onResumeConfiguration();
    else open();
  }
  function rememberSidebarOpener() {
    const target = document.activeElement;
    if (target instanceof HTMLElement && !target.closest('.collaboration-sidebar')) {
      setSidebarOpener(target.closest('.navigation-menu')?.querySelector<HTMLElement>(':scope > button') ?? target);
    }
  }
  function closeContextSidebar() {
    if (contextLocked) return;
    collaboration.close();
    window.requestAnimationFrame(() => {
      if (sidebarOpener?.isConnected && !sidebarOpener.closest('[hidden], [inert]') && !document.querySelector('[role="dialog"][aria-modal="true"]')) sidebarOpener.focus({ preventScroll: true });
    });
  }
  function openInspector(view: InspectorView) {
    if (contextLocked && view !== inspectorView) return;
    rememberSidebarOpener();
    if (!inspectorView) inspectorOpenedFromSidebar.current = collaboration.open;
    if (view !== inspectorView && inspectorView) inspectorHistory.current.push(inspectorView);
    setInspectorView(view); collaboration.reveal();
    if (view === 'usage') setAuthorization(true);
    if (view === 'progress') setProgressOpen(true);
    if (view === 'shared') setSharedMaterialsOpen(true);
  }
  function closeInspector() {
    if (contextLocked) return;
    const previous = inspectorHistory.current.pop() ?? null;
    setInspectorView(previous);
    if (!previous && !inspectorOpenedFromSidebar.current) closeContextSidebar();
  }
  function showWorkspace(view: WorkspaceView) {
    if (contextLocked) return;
    rememberSidebarOpener();
    setInspectorView(null); inspectorHistory.current = []; setSideView('collaboration'); setWorkspaceView(view);
    if (view === 'team') setSetup(true);
  }
  const [manualTeam, setManualTeam] = useState(false);
  function openTeam(section: 'team' | 'mode' = 'team') {
    if (contextLocked && workspaceView !== 'team') return;
    if (section === 'mode') setManualTeam(true);
    rememberSidebarOpener(); showWorkspace('team'); setTeamSection(current => ({ id: current.id + 1, section })); collaboration.reveal();
  }
  const [starting, setStarting] = useState<{ instanceId?: string; runtime?: string; createNew?: boolean } | null>(null); const [nativeProfile, setNativeProfile] = useState<string | null>(null);
  useEffect(() => { if (!starting && !setup && !nativeProfile) setConfigurationError(undefined); }, [starting, setup, nativeProfile]);
  const [agentPicker, setAgentPicker] = useState(false); const [modelPicker, setModelPicker] = useState<string | null>(null);
  const [unifiedPicker, setUnifiedPicker] = useState<{ focus: 'agent' | 'model'; anchor: HTMLElement | null } | null>(null);
  const [effortPopover, setEffortPopover] = useState<{ anchor: HTMLElement | null; modelAnchor: HTMLElement | null } | null>(null);
  const [installGuideRuntime, setInstallGuideRuntime] = useState<string | null>(null);
  const [installRechecking, setInstallRechecking] = useState(false);
  const [installDetectionError, setInstallDetectionError] = useState<string | undefined>(undefined);
  // While a turn is running, submissions always land in the pending queue tray above the composer
  // so the user decides per item whether to steer immediately or wait for the current turn to end.
  const intent: ComposerIntent = 'queue';
  const [quickStartMode, setQuickStartMode] = useState<'automatic' | 'fine'>('automatic');
  const [preferredQuickRuntime, setPreferredQuickRuntime] = useState<string | null>(null);
  const [localDraftFocusRequest, setLocalDraftFocusRequest] = useState(0);
  const queue = useComposerQueue(conversationKey(initialProject));
  const mainReferences = useDraftReferences(conversationKey(initialProject));
  function restoreStashedDraft(stashed: StashedComposerDraft | null) {
    if (!stashed) return;
    liveMainDraftRef.current = stashed.text;
    onMainDraft(stashed.text);
    if (stashed.references) mainReferences.replace(stashed.references);
  }
  const queueEdit = queue.editing;
  const draft = queueEdit?.text ?? mainDraft;
  const onDraft = queueEdit ? queue.writeEditText : onMainDraft;
  const references = queueEdit ? queue.editingReferences : mainReferences;
  const [evidenceTarget, setEvidenceTarget] = useState<MaterialEvidenceRef | null>(null);
  const [queueSending, setQueueSending] = useState<string | null>(null);
  const queueFlight = useRef(false);
  const composerInput = useRef<HTMLTextAreaElement>(null);
  const conversationScrollRef = useRef<HTMLDivElement | null>(null);
  const [scrollToBottomNonce, setScrollToBottomNonce] = useState(0);
  const requestScrollToBottom = useCallback(() => {
    setScrollToBottomNonce(value => value + 1);
  }, []);
  const [resourcePicker, setResourcePicker] = useState<{ range?: { start: number; end: number }; anchor: HTMLElement | null } | null>(null);
  const resourceDraftFocus = useRef(false);
  useEffect(() => {
    if (resourcePicker || !resourceDraftFocus.current) return;
    resourceDraftFocus.current = false;
    const input = composerInput.current;
    if (!visible || !input || input.disabled || input.closest('[hidden], [inert]') || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
    // Run after the picker unmounts and Modal restores its opener, with the inserted draft committed.
    input.focus(); input.setSelectionRange(input.value.length, input.value.length);
  }, [resourcePicker, draft, visible]);
  const [modelObservation, setModelObservation] = useState<{ session: string; value: AttemptObservation | null } | null>(null);
  const choiceAnchor = useRef<HTMLElement | null>(null);
  const [sideView, setSideView] = useState<'collaboration' | 'material'>(pinnedMaterial ? 'material' : 'collaboration');
  const [materialFocusRequest, setMaterialFocusRequest] = useState(0);
  const [workspaceView, setWorkspaceView] = useState<WorkspaceView>('tasks');
  const [filesVisited, setFilesVisited] = useState(false);
  const [gitVisited, setGitVisited] = useState(false);
  const [activeDiagramPath, setActiveDiagramPath] = useState<string | null>(null);
  const [diagramsVisited, setDiagramsVisited] = useState(false);
  const [diagramCount, setDiagramCount] = useState(0);
  const [browserVisited, setBrowserVisited] = useState(false);
  const [browserActive, setBrowserActive] = useState(false);
  const diagramFlushRef = useRef<(() => Promise<void>) | null>(null);
  const diagramClient = useMemo(() => api.diagramSyncClient(), [api]);
  const bookmarkScope = bookmarkScopeKey(project.project_id, project.conversation_id);
  const bookmarks = useConversationBookmarks(bookmarkScope);
  const bookmarkedIds = useMemo(() => bookmarks.bookmarks.map(item => item.messageId), [bookmarks.bookmarks]);
  const [bookmarkLocate, setBookmarkLocate] = useState<{ id: number; key: string; label: string; retainFocus: true } | null>(null);
  const bookmarkLocateSeq = useRef(0);
  const lastSearchLocateId = useRef<number | null>(null);
  useEffect(() => {
    const nextId = searchNavigation?.item.kind === 'message' ? searchNavigation.id : null;
    if (nextId !== lastSearchLocateId.current) {
      lastSearchLocateId.current = nextId;
      if (nextId !== null) setBookmarkLocate(null);
    }
  }, [searchNavigation]);
  const jumpToBookmark = useCallback((messageId: string) => {
    const stripped = messageId.startsWith('message:') ? messageId.slice('message:'.length) : messageId;
    setBookmarkLocate({ id: -(++bookmarkLocateSeq.current), key: `message:${stripped}`, label: '收藏消息', retainFocus: true });
  }, []);
  const imageCacheRef = useRef<Map<string, string>>(new Map());
  const imageInFlightRef = useRef<Map<string, Promise<string | null>>>(new Map());
  const imageScopeRef = useRef(0);
  useEffect(() => {
    const scope = ++imageScopeRef.current;
    return () => {
      if (imageScopeRef.current === scope) imageScopeRef.current += 1;
      for (const url of imageCacheRef.current.values()) URL.revokeObjectURL(url);
      imageCacheRef.current.clear();
      imageInFlightRef.current.clear();
    };
  }, [api, project.project_id]);
  const loadWorkspaceImage = useCallback(async (rawPath: string): Promise<string | null> => {
    const key = rawPath.replace(/\\/g, '/');
    const cache = imageCacheRef.current;
    const cached = cache.get(key);
    if (cached) {
      cache.delete(key);
      cache.set(key, cached);
      return cached;
    }
    const existingFlight = imageInFlightRef.current.get(key);
    if (existingFlight) return existingFlight;
    const scope = imageScopeRef.current;
    const request = (async (): Promise<string | null> => {
      try {
        const snap = await api.workspaceFile(project.project_id, rawPath);
        if (imageScopeRef.current !== scope) return null;
        const media = snap.media_type.toLowerCase().split(';', 1)[0].trim();
        if (!media.startsWith('image/') && !isImageAttachment(rawPath)) return null;
        const objectUrl = URL.createObjectURL(snap.blob);
        if (imageScopeRef.current !== scope) {
          URL.revokeObjectURL(objectUrl);
          return null;
        }
        const existing = cache.get(key);
        if (existing && existing !== objectUrl) URL.revokeObjectURL(existing);
        cache.delete(key);
        cache.set(key, objectUrl);
        while (cache.size > MAX_WORKSPACE_IMAGE_CACHE) {
          const oldest = cache.keys().next().value;
          if (oldest === undefined) break;
          const evicted = cache.get(oldest);
          cache.delete(oldest);
          if (evicted) URL.revokeObjectURL(evicted);
        }
        return objectUrl;
      } catch {
        return null;
      }
    })();
    imageInFlightRef.current.set(key, request);
    void request.finally(() => {
      if (imageInFlightRef.current.get(key) === request) {
        imageInFlightRef.current.delete(key);
      }
    });
    return request;
  }, [api, project.project_id]);
  type LocalAttachmentMeta = { bytes?: number; mime?: string; previewUrl?: string };
  const [attachmentMeta, setAttachmentMeta] = useState<Record<string, LocalAttachmentMeta>>({});
  const attachmentMetaRef = useRef(attachmentMeta);
  attachmentMetaRef.current = attachmentMeta;
  const activeAttachmentPaths = useMemo(() => {
    const activeSet = new Set<string>();
    for (const file of mainReferences.value.files ?? []) activeSet.add(file.path.replace(/\\/g, '/'));
    for (const file of queue.editingReferences.value.files ?? []) activeSet.add(file.path.replace(/\\/g, '/'));
    for (const queued of queue.items) {
      for (const file of queued.references?.files ?? []) activeSet.add(file.path.replace(/\\/g, '/'));
    }
    return activeSet;
  }, [mainReferences.value.files, queue.editingReferences.value.files, queue.items]);
  const activeAttachmentPathsRef = useRef(activeAttachmentPaths);
  activeAttachmentPathsRef.current = activeAttachmentPaths;
  const attachmentMountedRef = useRef(true);
  useEffect(() => {
    setAttachmentMeta(current => {
      let changed = false;
      const next: Record<string, LocalAttachmentMeta> = {};
      for (const [pathKey, meta] of Object.entries(current)) {
        if (activeAttachmentPaths.has(pathKey)) {
          next[pathKey] = meta;
        } else {
          if (meta.previewUrl) URL.revokeObjectURL(meta.previewUrl);
          changed = true;
        }
      }
      return changed ? next : current;
    });
  }, [activeAttachmentPaths]);
  useEffect(() => {
    attachmentMountedRef.current = true;
    return () => {
      attachmentMountedRef.current = false;
      for (const meta of Object.values(attachmentMetaRef.current)) {
        if (meta.previewUrl) URL.revokeObjectURL(meta.previewUrl);
      }
    };
  }, []);
  const enrichedReferences = useMemo<DraftReferencesView>(() => {
    if (!references.value.files?.length) return references.value;
    return {
      ...references.value,
      files: references.value.files.map(file => {
        const meta = attachmentMeta[file.path.replace(/\\/g, '/')];
        return meta ? { ...file, ...meta } : file;
      }),
    };
  }, [references.value, attachmentMeta]);
  const [materialShelfView, setMaterialShelfView] = useState<'materials' | 'comments'>('materials');
  const [focusedPlanId, setFocusedPlanId] = useState<string | null>(null);
  const [taskFilter, setTaskFilter] = useState<CollaborationFilter>('current');
  const [currentWorkRequest, setCurrentWorkRequest] = useState(0);
  const [handoffRecovery, setHandoffRecovery] = useState(false);
  const [materialsOpen, setMaterialsOpen] = useState(false);
  const [runOutputs, setRunOutputs] = useState<RunOutputsTarget | null>(null);
  const [sharedMaterialsOpen, setSharedMaterialsOpen] = useState(false);
  const [materialTarget, setMaterialTarget] = useState<MaterialRef | undefined>();
  const [materialCommentFocus, setMaterialCommentFocus] = useState<{ material: MaterialRef; threadId: string; request: number } | null>(null);
  const materialCommentRequest = useRef(0);
  const [progressOpen, setProgressOpen] = useState(false);
  const [taskTarget, setTaskTarget] = useState<ChatTaskTarget | null>(null);
  const [worker, setWorker] = useState<WorkerCard | null>(null); const [workerRun, setWorkerRun] = useState<string | null>(null);
  const [openWorkerIds, setOpenWorkerIds] = useState<string[]>([]);
  const [question, setQuestion] = useState<ProjectSnapshot['pending_questions'][number] | null>(null);
  const questionMemory = useQuestionDrafts(conversationKey(initialProject));
  const questionDrafts = questionMemory.drafts;
  const [questionAttachments, setQuestionAttachments] = useState<Record<string, (QuestionAttachmentDraft & { path?: string })[]>>({});
  const questionAttachmentsRef = useLatest(questionAttachments);
  const activeConversationScope = conversationKey(project);
  useEffect(() => {
    setQuestionAttachments({});
    setOpenWorkerIds([]);
  }, [activeConversationScope]);
  const [questionOrigin, setQuestionOrigin] = useState<'automatic' | 'manual'>('manual');
  const [inlineQuestion, setInlineQuestion] = useState(false);
  const questionHasDraft = !!question && (hasQuestionDraft(questionDrafts[question.id]) || (questionAttachments[question.id]?.length ?? 0) > 0);
  const draftQuestionIds = Array.from(new Set([
    ...Object.keys(questionDrafts).filter(id => hasQuestionDraft(questionDrafts[id])),
    ...Object.keys(questionAttachments).filter(id => (questionAttachments[id]?.length ?? 0) > 0),
  ]));
  const answer = question ? questionDrafts[question.id]?.answer ?? '' : '';
  const questionOpener = useRef<HTMLElement | null>(null);
  const [questionFocusRequest, setQuestionFocusRequest] = useState(0);
  const consumedAttention = useRef<number | null>(null);
  const attentionFocusPending = useRef(false);
  const [attentionViewRequest, setAttentionViewRequest] = useState(0);
  function setAnswer(value: string) { if (question) questionMemory.answer(question.id, value); }
  function setQuestionForm(value: NativeQuestionFormState) { if (question) questionMemory.form(question.id, value); }
  function clearQuestionAttachments(questionId: string) {
    setQuestionAttachments(current => {
      if (!current[questionId]?.length) return current;
      const next = { ...current };
      delete next[questionId];
      return next;
    });
  }
  function removeQuestionAttachment(questionId: string, attachmentId: string) {
    setQuestionAttachments(current => {
      const existing = current[questionId];
      if (!existing?.length) return current;
      const filtered = existing.filter(item => item.id !== attachmentId);
      if (filtered.length === existing.length) return current;
      const next = { ...current };
      if (filtered.length > 0) next[questionId] = filtered;
      else delete next[questionId];
      return next;
    });
  }
  async function addQuestionAttachments(questionId: string, files: File[]) {
    if (!connected || command.locked || files.length === 0) return;
    const targetScope = conversationKey(projectRef.current);
    const targetProjectId = projectRef.current.project_id;
    const stamp = new Date().toTimeString().slice(0, 8).replace(/:/g, '');
    const entries = files.map((file, index) => {
      const name = /^image\.(png|jpe?g|gif|webp)$/i.test(file.name)
        ? `粘贴-${stamp}${files.length > 1 ? `-${index + 1}` : ''}.${file.name.split('.').pop()}`
        : file.name || `附件-${stamp}`;
      return {
        file,
        draft: {
          id: newId('qatt'),
          name,
          mimeType: file.type || undefined,
          sizeBytes: file.size,
          status: 'uploading' as const,
        },
      };
    });
    setQuestionAttachments(current => ({
      ...current,
      [questionId]: [...(current[questionId] ?? []), ...entries.map(item => item.draft)],
    }));
    for (const entry of entries) {
      try {
        const uploaded = await apiRef.current.uploadAttachment(targetProjectId, entry.file, entry.draft.name);
        if (!activeRef.current || conversationKey(projectRef.current) !== targetScope) return;
        setQuestionAttachments(current => {
          const list = current[questionId];
          if (!list?.some(item => item.id === entry.draft.id)) return current;
          return {
            ...current,
            [questionId]: list.map(item => (
              item.id === entry.draft.id
                ? { ...item, status: 'ready' as const, sizeBytes: uploaded.bytes ?? item.sizeBytes, path: uploaded.path, error: undefined }
                : item
            )),
          };
        });
      } catch (reason) {
        if (!activeRef.current || conversationKey(projectRef.current) !== targetScope) return;
        const message = asApiError(reason).message;
        setQuestionAttachments(current => {
          const list = current[questionId];
          if (!list?.some(item => item.id === entry.draft.id)) return current;
          return {
            ...current,
            [questionId]: list.map(item => (
              item.id === entry.draft.id
                ? { ...item, status: 'error' as const, error: message }
                : item
            )),
          };
        });
      }
    }
  }
  const [approval, setApproval] = useState<ProjectSnapshot['pending_approvals'][number] | null>(null);
  const [action, setAction] = useState<'send' | 'answer' | null>(null); const command = useCommand(onFailure);
  const [resumingAndSending, setResumingAndSending] = useState(false);
  useEffect(() => {
    if (!command.busy) setResumingAndSending(false);
  }, [command.busy]);
  const controlCommand = useCommand(onFailure); const [confirmProjectStop, setConfirmProjectStop] = useState(false);
  const [controlAction, setControlAction] = useState<'pause' | 'resume' | 'stop' | null>(null);
  const [recoveryItem, setRecoveryItem] = useState<RecoveryItem | null>(null);
  const onSnapshotRef = useLatest(onSnapshot);
  const update = useCallback((next: ProjectSnapshot) => {
    if (conversationKey(next) !== conversationKey(initialProject)) return;
    const prev = projectRef.current;
    if (BigInt(next.version) < BigInt(prev.version)) return;
    if (
      prev === next
      || (next.version === prev.version && sameProjectSnapshot(prev, next))
    ) {
      return;
    }
    latestSnapshotForPollRef.current = next;
    setProject(current => {
      if (BigInt(next.version) < BigInt(current.version)) return current;
      if (
        current === next
        || (next.version === current.version && sameProjectSnapshot(current, next))
      ) {
        return current;
      }
      return next;
    });
    onSnapshotRef.current(next);
  }, [initialProject.project_id, initialProject.conversation_id, onSnapshotRef, projectRef]);
  const refresh = useCallback((options?: { forceInstances?: boolean }): Promise<void> => {
    if (!activeRef.current) return Promise.resolve();
    if (readFlight.current) return readFlight.current;
    const forceInstances = options?.forceInstances !== false;
    const fence = snapshotFence.current;
    const token = fence.issueToken();
    const skipInitialProjectFetch = initialMatchesApi && !initialSnapshotUsedRef.current;
    if (skipInitialProjectFetch) initialSnapshotUsedRef.current = true;
    const request = (async () => {
      try {
        if (skipInitialProjectFetch) {
          const [directory, cards] = await Promise.all([api.instances(initialProject.project_id), api.workers(initialProject.project_id)]);
          if (!activeRef.current || !fence.accept(token)) return;
          const now = Date.now();
          lastInstancesFetchAtRef.current = now;
          lastSnapshotSuccessAtRef.current = now;
          lastProjectVersionRef.current = latestSnapshotForPollRef.current.version;
          instancesLoadedRef.current = true;
          consecutiveFailuresRef.current = 0;
          authBlockedApiRef.current = null;
          latestWorkersForPollRef.current = cards.items;
          setInstances(current => mergeInstancesStable(current, directory.items));
          setInstancesLoaded(true);
          setWorkers(current => mergeWorkersStable(current, cards.items));
          setReadyApi(api);
          setRefreshError('');
          onConnectedRef.current();
          return;
        }
        const needInstancesUpFront =
          forceInstances
          || !instancesLoadedRef.current
          || Date.now() - lastInstancesFetchAtRef.current >= INSTANCES_REFRESH_INTERVAL_MS;
        if (needInstancesUpFront) {
          const [next, directory, cards] = await Promise.all([
            api.project(initialProject.project_id),
            api.instances(initialProject.project_id),
            api.workers(initialProject.project_id),
          ]);
          if (!activeRef.current || !fence.isCurrent(token)) return;
          if (conversationKey(next) !== conversationKey(initialProject)) {
            throw new ApiError('conversation_scope_mismatch', '返回状态不属于当前对话，已停止更新；请重新核对连接。', 409);
          }
          if (!fence.accept(token)) return;
          const now = Date.now();
          lastInstancesFetchAtRef.current = now;
          lastSnapshotSuccessAtRef.current = now;
          lastProjectVersionRef.current = next.version;
          instancesLoadedRef.current = true;
          consecutiveFailuresRef.current = 0;
          authBlockedApiRef.current = null;
          latestWorkersForPollRef.current = cards.items;
          update(next);
          setInstances(current => mergeInstancesStable(current, directory.items));
          setInstancesLoaded(true);
          setWorkers(current => mergeWorkersStable(current, cards.items));
          setReadyApi(api);
          setRefreshError('');
          onConnectedRef.current();
          return;
        }
        const [next, cards] = await Promise.all([
          api.project(initialProject.project_id),
          api.workers(initialProject.project_id),
        ]);
        if (!activeRef.current || !fence.isCurrent(token)) return;
        if (conversationKey(next) !== conversationKey(initialProject)) {
          throw new ApiError('conversation_scope_mismatch', '返回状态不属于当前对话，已停止更新；请重新核对连接。', 409);
        }
        let directory: { items: AgentInstance[] } | null = null;
        if (next.version !== lastProjectVersionRef.current) {
          directory = await api.instances(initialProject.project_id);
          if (!activeRef.current || !fence.isCurrent(token)) return;
        }
        if (!fence.accept(token)) return;
        const now = Date.now();
        lastSnapshotSuccessAtRef.current = now;
        lastProjectVersionRef.current = next.version;
        consecutiveFailuresRef.current = 0;
        authBlockedApiRef.current = null;
        latestWorkersForPollRef.current = cards.items;
        if (directory) {
          lastInstancesFetchAtRef.current = now;
          instancesLoadedRef.current = true;
          setInstances(current => mergeInstancesStable(current, directory.items));
          setInstancesLoaded(true);
        }
        update(next);
        setWorkers(current => mergeWorkersStable(current, cards.items));
        setReadyApi(api);
        setRefreshError('');
        onConnectedRef.current();
      } catch (error) {
        if (fence.isCurrent(token)) {
          const next = asApiError(error);
          if (next.status === 401) {
            authBlockedApiRef.current = api;
            clearPollTimer();
          } else {
            consecutiveFailuresRef.current += 1;
          }
          setReadyApi(null);
          setRefreshError(next.message);
          onFailureRef.current(next);
          throw error;
        }
      }
    })();
    readFlight.current = request;
    void request.finally(() => { if (readFlight.current === request) readFlight.current = null; }).catch(() => undefined);
    return request;
  }, [api, clearPollTimer, initialMatchesApi, initialProject.project_id, initialProject.conversation_id, onConnectedRef, onFailureRef, update]);
  const invalidateAndRefresh = useCallback(() => {
    clearPollTimer();
    snapshotFence.current.advanceGeneration();
    readFlight.current = null;
    void refresh({ forceInstances: true })
      .catch(() => undefined)
      .finally(() => {
        schedulePollRef.current();
      });
  }, [clearPollTimer, refresh]);
  const retryRefresh = useCallback(() => {
    if (!activeRef.current) return;
    authBlockedApiRef.current = null;
    consecutiveFailuresRef.current = 0;
    clearPollTimer();
    snapshotFence.current.advanceGeneration();
    readFlight.current = null;
    setRefreshingSnapshot(true);
    if (feedErrorRef.current) feedRetry();
    void refresh({ forceInstances: true })
      .catch(() => undefined)
      .finally(() => {
        if (mountedRef.current) setRefreshingSnapshot(false);
        schedulePollRef.current();
      });
  }, [activeRef, clearPollTimer, feedErrorRef, feedRetry, refresh]);
  const handleRetryFeed = useCallback(() => {
    if (authBlockedApiRef.current === api) {
      retryRefresh();
      return;
    }
    feedRetry();
  }, [api, feedRetry, retryRefresh]);
  const autoAssembledConversationsRef = useRef<Set<string>>(new Set());
  // Conversations that already tried (or received) an automatic first-message title; one attempt per conversation.
  const autoTitleAttemptedRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!active || !visible || !connected || !instancesLoaded) return;
    // Only auto-assemble already-opened automatic-team conversations that have <= 1 registered assistant while multiple runtimes are installed.
    if (!project.coordinator || project.executor_ids.length > 0) return;
    if (instances.length > 1) return;
    const installedCount = runtimeOptions.filter(
      item => !item.custom && item.detection.status === 'found' && item.launch.state !== 'blocked',
    ).length;
    if (installedCount <= 1) return;
    const scopeKey = conversationKey(project);
    if (autoAssembledConversationsRef.current.has(scopeKey)) return;
    autoAssembledConversationsRef.current.add(scopeKey);
    let cancelled = false;
    void apiRef.current
      .assembleTeam(project.project_id, { command_id: newId('command') })
      .then(async result => {
        if (cancelled || !activeRef.current || !result.added.length) return;
        const directory = await apiRef.current.instances(project.project_id);
        if (cancelled || !activeRef.current) return;
        lastInstancesFetchAtRef.current = Date.now();
        instancesLoadedRef.current = true;
        setInstances(current => mergeInstancesStable(current, directory.items));
        setInstancesLoaded(true);
        invalidateAndRefresh();
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [
    active,
    activeRef,
    apiRef,
    connected,
    instances.length,
    instancesLoaded,
    project.conversation_id,
    project.coordinator,
    project.executor_ids.length,
    project.project_id,
    invalidateAndRefresh,
    runtimeOptions,
    visible,
  ]);
  useEffect(() => {
    const fence = switchFence.current;
    fence.advanceGeneration();
    return () => { fence.advanceGeneration(); };
  }, [initialProject.project_id, initialProject.conversation_id]);
  useEffect(() => {
    if (!active || !visible) {
      clearPollTimer();
      schedulePollRef.current = () => undefined;
      wakeOnInvalidateRef.current = () => undefined;
      return;
    }
    let live = true;
    let serviceStreamLive = getServiceStreamStatus() === 'live';
    let serviceEventTimer: number | undefined;
    let pendingForceInstances = false;
    const targetProjectId = initialProject.project_id;
    const targetConversationId = initialProject.conversation_id ?? initialProject.default_conversation_id ?? 'default';
    const isAuthBlocked = () => authBlockedApiRef.current === api;
    if (!isAuthBlocked()) consecutiveFailuresRef.current = 0;
    clearPollTimer();

    const clearServiceEventTimer = () => {
      if (serviceEventTimer !== undefined) {
        window.clearTimeout(serviceEventTimer);
        serviceEventTimer = undefined;
      }
    };

    const computeDelay = (): number | null => {
      if (!live || isAuthBlocked() || document.visibilityState === 'hidden') return null;
      if (consecutiveFailuresRef.current > 0) {
        return snapshotBackoffDelay(consecutiveFailuresRef.current);
      }
      if (serviceStreamLive) {
        return SNAPSHOT_LIVE_FALLBACK_POLL_MS;
      }
      const conversationActive = isConversationActiveForPolling(
        latestSnapshotForPollRef.current,
        latestWorkersForPollRef.current,
        feedStateRef.current,
        askingBtwForPollRef.current,
      );
      return feedStreamLiveRef.current && !conversationActive
        ? SNAPSHOT_IDLE_SSE_POLL_MS
        : SNAPSHOT_ACTIVE_POLL_MS;
    };

    const scheduleNext = (overrideDelay?: number) => {
      clearPollTimer();
      if (!live || readFlight.current) return;
      const delay = overrideDelay !== undefined ? overrideDelay : computeDelay();
      if (delay === null) return;
      pollTimerDelayRef.current = delay;
      pollTimerRef.current = window.setTimeout(() => {
        pollTimerRef.current = undefined;
        pollTimerDelayRef.current = null;
        if (live && !isAuthBlocked() && document.visibilityState !== 'hidden') {
          runRefresh({ forceInstances: false });
        }
      }, delay);
    };

    const runRefresh = (options: { forceInstances: boolean }) => {
      if (!live) return;
      clearPollTimer();
      void refresh(options)
        .catch(() => undefined)
        .finally(() => {
          if (live) scheduleNext();
        });
    };

    const schedulePushRefresh = (forceInstances: boolean, alsoRefreshFeed = false) => {
      if (!live || isAuthBlocked() || document.visibilityState === 'hidden') return;
      if (forceInstances) pendingForceInstances = true;
      clearServiceEventTimer();
      serviceEventTimer = window.setTimeout(() => {
        serviceEventTimer = undefined;
        const nextForce = pendingForceInstances;
        pendingForceInstances = false;
        if (!live || isAuthBlocked() || document.visibilityState === 'hidden') return;
        runRefresh({ forceInstances: nextForce });
        if (alsoRefreshFeed) feedRefresh();
      }, SERVICE_EVENT_DEBOUNCE_MS);
    };

    schedulePollRef.current = () => {
      if (live) scheduleNext();
    };

    wakeOnInvalidateRef.current = () => {
      if (!live || isAuthBlocked() || consecutiveFailuresRef.current > 0 || document.visibilityState === 'hidden') return;
      if (readFlight.current) return;
      const elapsed = Date.now() - lastSnapshotSuccessAtRef.current;
      if (elapsed >= SNAPSHOT_ACTIVE_POLL_MS) {
        runRefresh({ forceInstances: false });
      } else if (pollTimerDelayRef.current === null || pollTimerDelayRef.current > SNAPSHOT_ACTIVE_POLL_MS) {
        scheduleNext(Math.max(0, SNAPSHOT_ACTIVE_POLL_MS - elapsed));
      }
    };

    snapshotFence.current.advanceGeneration();
    readFlight.current = null;
    if (!isAuthBlocked() && document.visibilityState !== 'hidden') {
      runRefresh({ forceInstances: true });
    }

    const unsubConversation = subscribeServiceEvent('conversation', payload => {
      if (!live) return;
      if (payload.project_id !== targetProjectId) return;
      if (payload.conversation_id && payload.conversation_id !== targetConversationId) return;
      schedulePushRefresh(false, false);
    });
    const unsubResync = subscribeServiceEvent('resync', () => {
      if (!live) return;
      schedulePushRefresh(true, true);
    });
    const unsubStreamStatus = subscribeServiceStreamStatus(nextStatus => {
      if (!live) return;
      const nextLive = nextStatus === 'live';
      if (nextLive !== serviceStreamLive) {
        serviceStreamLive = nextLive;
        if (!readFlight.current) scheduleNext();
      }
    });

    const onVisibility = () => {
      if (!live) return;
      if (document.visibilityState === 'hidden') {
        clearPollTimer();
        clearServiceEventTimer();
        return;
      }
      if (isAuthBlocked()) return;
      consecutiveFailuresRef.current = 0;
      runRefresh({ forceInstances: true });
    };

    // The feed pauses and resumes with visibility itself; returning focus also asks it for news right away.
    const focus = () => {
      if (!live || document.visibilityState === 'hidden' || isAuthBlocked()) return;
      consecutiveFailuresRef.current = 0;
      runRefresh({ forceInstances: true });
      feedRefresh();
    };

    window.addEventListener('focus', focus);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      live = false;
      schedulePollRef.current = () => undefined;
      wakeOnInvalidateRef.current = () => undefined;
      snapshotFence.current.advanceGeneration();
      readFlight.current = null;
      clearPollTimer();
      clearServiceEventTimer();
      unsubConversation();
      unsubResync();
      unsubStreamStatus();
      window.removeEventListener('focus', focus);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [api, refresh, active, visible, feedRefresh, clearPollTimer, feedStateRef, feedStreamLiveRef, initialProject.project_id, initialProject.conversation_id, initialProject.default_conversation_id]);
  const prevServiceConnectedRef = useRef(serviceConnected);
  useEffect(() => {
    const wasConnected = prevServiceConnectedRef.current;
    prevServiceConnectedRef.current = serviceConnected;
    if (!wasConnected && serviceConnected && authBlockedApiRef.current === api) {
      authBlockedApiRef.current = null;
      consecutiveFailuresRef.current = 0;
      if (active && visible) {
        clearPollTimer();
        snapshotFence.current.advanceGeneration();
        readFlight.current = null;
        if (feedErrorRef.current) feedRetry();
        void refresh({ forceInstances: true })
          .catch(() => undefined)
          .finally(() => {
            schedulePollRef.current();
          });
      }
    }
  }, [api, serviceConnected, active, visible, clearPollTimer, feedErrorRef, feedRetry, refresh]);
  const prevStreamStatusRef = useRef(feed.streamStatus);
  useEffect(() => {
    const prev = prevStreamStatusRef.current;
    prevStreamStatusRef.current = feed.streamStatus;
    if (
      prev === 'live'
      && feed.streamStatus !== 'live'
      && active
      && visible
      && authBlockedApiRef.current !== api
      && consecutiveFailuresRef.current === 0
    ) {
      wakeOnInvalidateRef.current();
    }
  }, [api, feed.streamStatus, active, visible]);
  const otherDialogOpen = confirmProjectStop || conversationTeamOpen || !!starting && configurationFlow !== 'start' || agentPicker || !!modelPicker || !!unifiedPicker || !!effortPopover || !!installGuideRuntime || !!nativeProfile && configurationFlow !== 'source' || recovery || handoffRecovery || materialsOpen || !!recoveryItem || !!approval || !!resourcePicker || !!queueEdit || !!evidenceTarget;
  const questionNavigationLocked = !!question && (questionOrigin === 'manual' || questionHasDraft);
  const contextCommand = useLatest(() => {
    if (visible && !interactionLocked && !command.locked && !controlCommand.locked && !contextLocked && !otherDialogOpen && !questionNavigationLocked) collaboration.toggle();
  });
  useEffect(() => {
    const toggle = () => contextCommand.current(); window.addEventListener(CONTEXT_PANEL_COMMAND, toggle);
    return () => window.removeEventListener(CONTEXT_PANEL_COMMAND, toggle);
  }, [contextCommand]);
  useEffect(() => { onNavigationLock(command.locked || controlCommand.locked || contextNavigationLocked || otherDialogOpen || questionNavigationLocked); return () => onNavigationLock(false); }, [command.locked, controlCommand.locked, contextNavigationLocked, otherDialogOpen, questionNavigationLocked, onNavigationLock]);
  // Only coordinator questions need the user's default attention. Executor questions stay with the coordinator.
  useEffect(() => {
    if (question || !active || !visible || !connected || command.locked || command.error || controlCommand.locked || otherDialogOpen || configurationFlow || document.querySelector('[role="dialog"][aria-modal="true"]')) return;
    const next = project.pending_questions.find(item => !item.task_id && item.answer === null && !item.closed_reason && !questionMemory.collapsed.includes(item.id));
    if (!next) return;
    questionOpener.current = null;
    setQuestionOrigin('automatic'); setInlineQuestion(true); setQuestion(next);
  }, [question, active, visible, connected, command.locked, command.error, controlCommand.locked, otherDialogOpen, configurationFlow, project.pending_questions, questionMemory.collapsed]);
  useEffect(() => {
    if (!question || questionOrigin !== 'automatic' || questionHasDraft || command.locked || project.pending_questions.some(item => item.id === question.id && item.answer === null && !item.closed_reason)) return;
    const restoreInput = !!document.activeElement?.closest('.composer-question-card');
    setQuestion(null);
    if (restoreInput) window.requestAnimationFrame(() => { if (document.activeElement === document.body && !document.querySelector('[role="dialog"][aria-modal="true"]')) composerInput.current?.focus({ preventScroll: true }); });
  }, [question, questionOrigin, questionHasDraft, command.locked, project.pending_questions]);
  const coordinatorId = project.coordinator?.instance_id;
  const coordinator = instances.find(instance => instance.instance_id === coordinatorId);
  const coordinatorTurn = useMemo(() => coordinatorId ? latestTurn(feed.feed, turn => turn.role === 'coordinator' && turn.instance_id === coordinatorId) : null, [feed.feed, coordinatorId]);
  const [dismissedInterruptedTurnId, setDismissedInterruptedTurnId] = useState<string | null>(null);
  const coordinatorTurnHasOutput = useMemo(() => {
    if (!coordinatorTurn) return false;
    const turnId = coordinatorTurn.id;
    return Object.values(feed.feed.messages).some(m => m.turn_id === turnId && m.author === 'coordinator')
      || Object.values(feed.feed.activities).some(a => a.turn_id === turnId);
  }, [coordinatorTurn, feed.feed.messages, feed.feed.activities]);
  const coordinatorTurnHasSignal = Boolean(
    coordinatorTurn && (
      coordinatorTurnHasOutput
      || coordinatorTurn.started_at_ms !== null
      || coordinatorTurn.last_activity_at_ms != null
    ),
  );
  useEffect(() => {
    setDismissedInterruptedTurnId(null);
  }, [project.project_id, project.conversation_id]);
  const coordinatorCatalog = useNativeModels(api, project.project_id, coordinator?.runtime, connected && Boolean(coordinator), undefined, coordinator);
  const coordinatorCatalogDefault = coordinatorCatalog.value?.native_models?.current?.trim() || coordinatorCatalog.value?.default_model?.trim() || null;
  const coordinatorDefaultModel = coordinatorCatalogDefault ?? coordinator?.configured_model?.trim() ?? null;
  const coordinatorComposerDefaultModel = coordinatorTurn?.observed_model?.trim() || coordinator?.configured_model?.trim() || coordinatorCatalogDefault;
  const coordinatorEffectiveModel = coordinator?.model?.trim() || coordinatorDefaultModel;
  const coordinatorModelThinking = coordinatorEffectiveModel
    ? coordinatorCatalog.items.find(item => item.id === coordinatorEffectiveModel)?.thinking?.current ?? null
    : null;
  const nativeThinking = coordinator?.reasoning_effort == null
    ? (coordinatorCatalog.value?.thinking?.current ?? coordinatorModelThinking ?? coordinatorCatalog.value?.default_thinking ?? null)
    : null;
  const modelInstance = instances.find(instance => instance.instance_id === modelPicker);
  const sourceInstance = instances.find(instance => instance.instance_id === nativeProfile);
  const sessionId = project.coordinator?.session_id;
  useEffect(() => {
    const fence = observationFence.current;
    fence.advanceGeneration();
    if (!sessionId || !connected || !visible) return;
    const token = fence.issueToken();
    void (async () => {
      let cursor: string | null = null;
      const seenCursors = new Set<string>();
      do {
        const page = await api.sessions(cursor);
        if (!fence.isCurrent(token)) return;
        const found = page.items.find(item => item.session_id === sessionId);
        if (found) {
          if (fence.accept(token)) setModelObservation({ session: sessionId, value: found.current_attempt.observation ?? null });
          return;
        }
        const nextCursor = page.next_after;
        if (!nextCursor || nextCursor === cursor || seenCursors.has(nextCursor)) break;
        seenCursors.add(nextCursor);
        cursor = nextCursor;
      } while (cursor && fence.isCurrent(token));
      if (fence.accept(token)) setModelObservation({ session: sessionId, value: null });
    })().catch(() => {
      if (fence.accept(token)) setModelObservation({ session: sessionId, value: null });
    });
    return () => { fence.advanceGeneration(); };
  }, [api, sessionId, connected, visible, coordinator?.version, project.coordinator_process?.state, coordinatorTurn?.observed_model]);
  const source = coordinator ? modelSource(coordinator, modelObservation?.session === sessionId ? modelObservation?.value : undefined) : undefined;
  const coordinatorRuntime = coordinator
    ? runtimeOptions.find(item => item.runtime === coordinator.runtime)
    : undefined;
  const coordinatorControls = coordinator
    ? controlsForModel(
        coordinatorCatalog.value,
        coordinatorCatalog.items,
        coordinator.model ?? null,
        coordinatorDefaultModel,
        coordinator.model ?? null,
      )
    : undefined;
  const coordinatorEffortAvailability = coordinator
    ? computeEffortAvailability({
        catalogValue: coordinatorCatalog.value,
        catalogItems: coordinatorCatalog.items,
        catalogLoading: coordinatorCatalog.loading,
        catalogError: coordinatorCatalog.error,
        runtime: coordinatorRuntime,
        recordedSource: source ?? modelSource(coordinator),
        currentModel: coordinator.model ?? null,
        resolvedNativeDefault: coordinatorDefaultModel,
        model: coordinator.model ?? null,
      })
    : null;
  function chooseModel(instanceId: string) { openConfiguration(() => { choiceAnchor.current = document.activeElement as HTMLElement | null; setModelPicker(instanceId); }); }
  const refreshQuietly = () => void refresh().catch(() => undefined);
  function committed(next: ProjectSnapshot) {
    update(next);
    invalidateAndRefresh();
    feedRefresh();
  }
  function modeCommitted(next: ProjectSnapshot) {
    const prev = projectRef.current;
    if (next.coordinator?.instance_id !== prev.coordinator?.instance_id) {
      committed(next);
      return;
    }
    update(next);
    if (next.mode !== prev.mode) {
      publishToast({
        id: 'chat-mode-switched',
        message: `已切换为${next.mode === 'fine' ? '精细模式' : '自动模式'}`,
        tone: 'info',
        durationMs: 2000,
      });
    }
  }
  const pendingSettingsCommitsRef = useRef<Set<Promise<unknown>>>(new Set());
  const trackSettingsCommit = useCallback(<T,>(task: () => Promise<T>): Promise<T> => {
    const promise = Promise.resolve().then(task);
    pendingSettingsCommitsRef.current.add(promise);
    void promise.finally(() => {
      pendingSettingsCommitsRef.current.delete(promise);
    });
    return promise;
  }, []);
  const waitForPendingSettingsCommits = useCallback(async () => {
    while (pendingSettingsCommitsRef.current.size > 0) {
      await Promise.allSettled([...pendingSettingsCommitsRef.current]);
    }
  }, []);
  function rememberInstance(instance: AgentInstance) {
    setInstances(current => current.some(item => item.instance_id === instance.instance_id)
      ? current.map(item => item.instance_id === instance.instance_id && BigInt(item.version) <= BigInt(instance.version) ? instance : item)
      : [...current, instance]);
  }
  function modelSaved(instance: AgentInstance) {
    setModelPicker(null);
    const prev = instances.find(item => item.instance_id === instance.instance_id);
    let message = `${instance.label} · 模型配置已保存`;
    if (prev) {
      const modelChanged = (prev.model ?? null) !== (instance.model ?? null);
      const effortChanged = (prev.reasoning_effort ?? null) !== (instance.reasoning_effort ?? null);
      const serviceTierChanged = (prev.service_tier ?? null) !== (instance.service_tier ?? null);
      const fastModeChanged = (prev.fast_mode ?? null) !== (instance.fast_mode ?? null);
      const ultracodeChanged = (prev.ultracode ?? null) !== (instance.ultracode ?? null);
      if (!modelChanged && !effortChanged && serviceTierChanged && !fastModeChanged && !ultracodeChanged) {
        const tierLabel = instance.service_tier
          ? serviceTierDisplayLabel(instance.service_tier, coordinatorControls?.service_tiers)
          : '默认';
        message = `${instance.label} · 速度档位已切换为「${tierLabel}」`;
      } else if (!modelChanged && !effortChanged && !serviceTierChanged && fastModeChanged && !ultracodeChanged) {
        message = instance.fast_mode
          ? `${instance.label} · 已开启快速模式`
          : `${instance.label} · 已关闭快速模式`;
      } else if (!modelChanged && !effortChanged && !serviceTierChanged && !fastModeChanged && ultracodeChanged) {
        message = instance.ultracode
          ? `${instance.label} · 已开启 Ultracode`
          : `${instance.label} · 已关闭 Ultracode`;
      } else if (!modelChanged && effortChanged) {
        message = instance.reasoning_effort
          ? `${instance.label} · 思考深度已切换为「${effortHeadlineLabel(instance.reasoning_effort)}」`
          : `${instance.label} · 已恢复默认思考深度`;
      } else if (modelChanged && !effortChanged) {
        const nextModel = effectiveInstanceModel(instance);
        message = `${instance.label} · 模型已切换为「${nextModel ? shortModelName(nextModel) : modelDefault(instance.runtime)}」`;
      } else if (modelChanged && effortChanged) {
        message = `${instance.label} · 模型与思考深度已更新`;
      } else if (serviceTierChanged || fastModeChanged || ultracodeChanged) {
        message = `${instance.label} · 运行选项已保存`;
      }
    }
    publishToast({ id: 'chat-configuration-saved', message, tone: 'success' });
    rememberInstance(instance);
    invalidateAndRefresh();
  }
  const composerLocked = interactionLocked || (command.locked && action === 'send' && !queueSending);
  const messageDraftLocked = composerLocked || Boolean(queueEdit);
  function insertMessageDraft(text: string, quote: boolean): string | void {
    if (queueEdit) return '正在编辑待发送草稿，请先保存或取消编辑后再加入主草稿。';
    const input = composerInput.current;
    if (!visible || messageDraftLocked || !input || input.disabled || input.closest('[hidden], [inert]')) return '当前输入区暂不可编辑，请返回对话后再加入草稿。';
    const next = appendMessageDraft(mainDraft, text, quote);
    if ('error' in next) return next.error;
    draftTouchedRef.current = true;
    liveMainDraftRef.current = next.text;
    onMainDraft(next.text);
    window.requestAnimationFrame(() => {
      if (composerInput.current !== input || input.disabled || input.value !== next.text || input.closest('[hidden], [inert]')) return;
      input.focus({ preventScroll: true }); input.setSelectionRange(next.text.length, next.text.length); input.scrollTop = input.scrollHeight;
    });
  }
  /**
   * Give a conversation a readable name from its first user message while it still carries a placeholder
   * title. Best-effort and silent: a user-chosen name is never touched, and any failure (offline, conflict,
   * older service) clears the attempt mark so a later retry or backfill can still succeed.
   */
  function maybeAutoTitleConversation(text: string) {
    const conversationId = project.conversation_id;
    const isScratch = Boolean(project.is_scratch);
    if (!conversationId) return;
    const isDefaultConversation =
      conversationId === 'default' ||
      (Boolean(project.default_conversation_id) && conversationId === project.default_conversation_id);
    if (autoTitleAttemptedRef.current.has(conversationId)) return;
    if (!shouldAutoTitleConversation(project.conversation_name, isDefaultConversation, { isScratch })) return;
    const title = deriveConversationTitle(text);
    if (!title) return;
    autoTitleAttemptedRef.current.add(conversationId);
    const projectId = project.project_id;
    void apiRef.current.renameConversation(projectId, conversationId, { command_id: newId('command'), name: title })
      .then(summary => {
        if (!activeRef.current) return;
        const current = projectRef.current;
        if (
          current.project_id !== projectId
          || current.conversation_id !== conversationId
          || !shouldAutoTitleConversation(current.conversation_name, isDefaultConversation, { isScratch })
        ) {
          return;
        }
        const updated = { ...current, conversation_name: summary.name };
        setProject(prev => (
          prev.project_id === projectId
          && prev.conversation_id === conversationId
          && shouldAutoTitleConversation(prev.conversation_name, isDefaultConversation, { isScratch })
            ? { ...prev, conversation_name: summary.name }
            : prev
        ));
        onSnapshot(updated);
        invalidateAndRefresh();
      })
      .catch(() => {
        autoTitleAttemptedRef.current.delete(conversationId);
      });
  }
  function regenerateConversationTitle() {
    const conversationId = project.conversation_id;
    if (!connected || !conversationId) {
      publishToast({ id: 'regen-title-unavailable', message: '当前对话暂不支持重新生成标题。', tone: 'info' });
      return;
    }
    const firstUserMessage = messages.find(
      item => item.author === 'user' && item.kind === 'text' && (item.display_text ?? item.text).trim().length > 0,
    );
    const sourceText = firstUserMessage ? (firstUserMessage.display_text ?? firstUserMessage.text) : draft;
    const derived = deriveConversationTitle(sourceText);
    if (!derived) {
      publishToast({ id: 'regen-title-empty', message: '请先发送一条消息，再根据对话内容生成标题。', tone: 'info' });
      return;
    }
    const projectId = project.project_id;
    void apiRef.current.renameConversation(projectId, conversationId, { command_id: newId('command'), name: derived })
      .then(summary => {
        if (!activeRef.current) return;
        const current = projectRef.current;
        if (current.project_id !== projectId || current.conversation_id !== conversationId) return;
        const updated = { ...current, conversation_name: summary.name };
        setProject(prev => (
          prev.project_id === projectId && prev.conversation_id === conversationId
            ? { ...prev, conversation_name: summary.name }
            : prev
        ));
        onSnapshot(updated);
        invalidateAndRefresh();
        publishToast({ id: 'regen-title-ok', message: `对话标题已更新为「${summary.name}」`, tone: 'success' });
      })
      .catch(error => {
        if (!activeRef.current) return;
        publishToast({ id: 'regen-title-error', message: `未能更新标题：${asApiError(error).message}`, tone: 'error' });
      });
  }
  type OptimisticBtwEntry = {
    commandId: string;
    question: string;
    status: 'asking' | 'error';
    error: string | null;
    askedAtMs: number;
  };
  const [btwOpen, setBtwOpen] = useState(false);
  const [btwDismissedIds, setBtwDismissedIds] = useState<string[]>([]);
  const [optimisticBtw, setOptimisticBtw] = useState<OptimisticBtwEntry[]>([]);
  useEffect(() => {
    setBtwOpen(false);
    setBtwDismissedIds([]);
    setOptimisticBtw([]);
  }, [activeConversationScope]);
  useEffect(() => {
    const serverCommandIds = new Set((project.side_questions ?? []).map(item => item.command_id));
    if (serverCommandIds.size === 0) return;
    setOptimisticBtw(current => {
      const next = current.filter(item => !serverCommandIds.has(item.commandId));
      return next.length === current.length ? current : next;
    });
  }, [project.side_questions]);
  const sideQuestionSupported = project.side_question?.supported === true;
  const sideQuestionAvailable = project.side_question?.available === true;
  const sideQuestionDisabledReason = !connected
    ? '当前未连接本地服务。'
    : project.side_question
      ? (project.side_question.available ? null : (project.side_question.reason || '当前暂不支持旁路提问。'))
      : '当前服务暂未提供旁路提问能力。';
  const btwExchanges = useMemo<BtwExchange[]>(() => {
    const dismissed = new Set(btwDismissedIds);
    const serverItems = (project.side_questions ?? []).filter(
      item => !dismissed.has(item.id) && !dismissed.has(item.command_id),
    );
    const serverCommandIds = new Set((project.side_questions ?? []).map(item => item.command_id));
    const fromServer = sideQuestionsToBtwExchanges(serverItems);
    const pendingLocal: BtwExchange[] = optimisticBtw
      .filter(item => !serverCommandIds.has(item.commandId) && !dismissed.has(item.commandId))
      .map(item => ({
        id: item.commandId,
        question: item.question,
        answer: null,
        status: item.status,
        error: item.error,
        askedAtMs: item.askedAtMs,
      }));
    return [...fromServer, ...pendingLocal];
  }, [project.side_questions, optimisticBtw, btwDismissedIds]);
  const askingBtwCount = useMemo(
    () => btwExchanges.filter(item => item.status === 'asking').length,
    [btwExchanges],
  );
  const hasAskingBtw = useMemo(
    () => (project.side_questions ?? []).some(item => item.status === 'asking')
      || optimisticBtw.some(item => item.status === 'asking'),
    [project.side_questions, optimisticBtw],
  );
  askingBtwForPollRef.current = hasAskingBtw;
  // Drive /btw completion updates from serviceEventStream `conversation` events when live;
  // only fall back to a gentle 4s poll if the unified stream is not live.
  useEffect(() => {
    if (!hasAskingBtw || !connected || !active || !visible) return;
    const targetProjectId = project.project_id;
    const targetScope = activeConversationScope;
    let cancelled = false;
    let inFlight = false;
    let fallbackTimer: number | undefined;
    const poll = () => {
      if (cancelled || inFlight || document.visibilityState === 'hidden') return;
      inFlight = true;
      void apiRef.current.project(targetProjectId)
        .then(next => {
          if (cancelled || !activeRef.current || conversationKey(projectRef.current) !== targetScope) return;
          update(next);
        })
        .catch(() => undefined)
        .finally(() => {
          inFlight = false;
        });
    };
    const syncTimer = (status: ReturnType<typeof getServiceStreamStatus>) => {
      if (status === 'live') {
        if (fallbackTimer !== undefined) {
          window.clearInterval(fallbackTimer);
          fallbackTimer = undefined;
        }
        return;
      }
      if (fallbackTimer === undefined) {
        fallbackTimer = window.setInterval(poll, BTW_FALLBACK_POLL_MS);
      }
    };
    syncTimer(getServiceStreamStatus());
    const unsubStatus = subscribeServiceStreamStatus(syncTimer);
    return () => {
      cancelled = true;
      unsubStatus();
      if (fallbackTimer !== undefined) window.clearInterval(fallbackTimer);
    };
  }, [hasAskingBtw, connected, active, visible, project.project_id, activeConversationScope, apiRef, activeRef, projectRef, update]);
  async function askSideQuestion(questionText: string): Promise<void> {
    const trimmed = questionText.trim();
    if (!trimmed) return;
    if (!connected || !sideQuestionAvailable) {
      throw new ApiError('side_question_unavailable', sideQuestionDisabledReason ?? '当前暂不支持旁路提问。', 409);
    }
    const targetProjectId = projectRef.current.project_id;
    const targetScope = conversationKey(projectRef.current);
    const commandId = newId('btw');
    const askedAtMs = Date.now();
    setOptimisticBtw(current => [
      ...current,
      { commandId, question: trimmed, status: 'asking', error: null, askedAtMs },
    ]);
    try {
      const next = await apiRef.current.askSideQuestion(targetProjectId, {
        command_id: commandId,
        question: trimmed,
      });
      if (!mountedRef.current || !activeRef.current || conversationKey(projectRef.current) !== targetScope) return;
      update(next);
      if ((next.side_questions ?? []).some(item => item.command_id === commandId)) {
        setOptimisticBtw(current => current.filter(item => item.commandId !== commandId));
      }
    } catch (error) {
      const apiError = asApiError(error);
      if (mountedRef.current && activeRef.current && conversationKey(projectRef.current) === targetScope) {
        setOptimisticBtw(current => current.map(item => (
          item.commandId === commandId
            ? { ...item, status: 'error', error: apiError.message }
            : item
        )));
        if (apiError.status === 401 || apiError.status === 403) onFailure(apiError);
      }
      throw apiError;
    }
  }
  function clearBtwExchanges() {
    const serverIds = (projectRef.current.side_questions ?? []).flatMap(item => [item.id, item.command_id]);
    const localIds = optimisticBtw.map(item => item.commandId);
    setBtwDismissedIds(current => Array.from(new Set([...current, ...serverIds, ...localIds])));
    setOptimisticBtw([]);
  }
  async function enrichTextWithConversationRefs(rawText: string): Promise<string> {
    const selfConvId = (projectRef.current.conversation_id ?? projectRef.current.default_conversation_id ?? 'default').toLowerCase();
    const ids = extractConversationIds(rawText)
      .filter(id => id !== selfConvId)
      .slice(0, 4);
    if (!ids.length || typeof apiRef.current.resolveConversation !== 'function') return rawText;
    const resolved = await Promise.all(
      ids.map(id =>
        apiRef.current.resolveConversation(id, { includeExcerpt: true }).catch(() => null),
      ),
    );
    const found = resolved.filter((item): item is ResolvedConversationRef => Boolean(item?.found));
    const block = formatReferencedConversationsBlock(found);
    return block ? `${rawText}\n\n${block}` : rawText;
  }
  function resumeAndSend(onSubmitted?: () => void) {
    const hasReferences = references.value.evidence.length > 0 || references.value.resources.length > 0 || !!references.value.files?.length;
    if ((!draft.trim() && !hasReferences) || !canResumeAndSend) return;
    const submittedText = draft;
    const submittedReferences = references.value;
    const cleanText = draft.trim();
    const message = { text: cleanText, ...messageReferences(submittedReferences, draft) };
    let enrichedMessagePromise: Promise<typeof message> | null = null;
    const resolveMessage = () => (
      enrichedMessagePromise ??= enrichTextWithConversationRefs(cleanText).then(text => ({ ...message, text }))
    );
    const ids = { resume: newId('command'), send: newId('command') };
    let resumedSnapshot: ProjectSnapshot | null = null;
    let quickStartSend: (() => Promise<ProjectSnapshot>) | null = null;
    setAction('send');
    setRetryNotice('');
    setResumingAndSending(true);
    requestScrollToBottom();
    command.execute(
      async () => {
        const outboundMessage = await resolveMessage();
        if (!resumedSnapshot) {
          const resumed = await retryOnceOnProjectConflict(
            apiRef.current,
            project.project_id,
            () => apiRef.current.controlProject(project.project_id, {
              command_id: ids.resume,
              expected_version: project.version,
              action: 'resume',
              scope: { kind: 'project' },
            }),
            fresh => {
              if (fresh.status !== 'paused') return () => Promise.resolve(fresh);
              if (!fresh.available_actions.includes('resume') || fresh.handoff_pending) return null;
              return () => apiRef.current.controlProject(fresh.project_id, {
                command_id: newId('command'),
                expected_version: fresh.version,
                action: 'resume',
                scope: { kind: 'project' },
              });
            },
            update,
          );
          resumedSnapshot = resumed;
          update(resumed);
        }
        if (!resumedSnapshot.coordinator && canQuickStart(resumedSnapshot)) {
          if (!quickStartSend) {
            quickStartSend = quickStart(apiRef.current, resumedSnapshot.project_id, outboundMessage, resumedSnapshot);
          }
          const sent = await quickStartSend();
          return { kind: 'sent' as const, project: sent };
        }
        if (!resumedSnapshot.available_actions.includes('send')) {
          return { kind: 'resumed_only' as const, project: resumedSnapshot };
        }
        const sent = await retryOnceOnProjectConflict(
          apiRef.current,
          resumedSnapshot.project_id,
          () => apiRef.current.sendMessage(resumedSnapshot!.project_id, {
            ...outboundMessage,
            command_id: ids.send,
            expected_version: resumedSnapshot!.version,
          }),
          fresh => {
            if (!fresh.available_actions.includes('send')) return null;
            return () => apiRef.current.sendMessage(fresh.project_id, {
              ...outboundMessage,
              command_id: newId('command'),
              expected_version: fresh.version,
            });
          },
          update,
        );
        return { kind: 'sent' as const, project: sent };
      },
      result => {
        setResumingAndSending(false);
        if (result.kind === 'sent') {
          onMainDraft('', submittedText);
          mainReferences.clear(submittedReferences);
          committed(result.project);
          requestScrollToBottom();
          maybeAutoTitleConversation(cleanText);
          if (onSubmitted) {
            onNavigationLock(false);
            onSubmitted();
          }
        } else {
          committed(result.project);
          publishToast({
            id: 'resume-send-blocked',
            message: '对话已恢复，当前暂不能发送，草稿已保留。',
            tone: 'info',
          });
        }
      },
    );
  }
  function send(onSubmitted?: () => void) {
    const hasReferences = references.value.evidence.length > 0 || references.value.resources.length > 0 || !!references.value.files?.length;
    const btwQuestion = parseBtwCommand(draft);
    const bareBtw = isBareBtwCommand(draft);
    if (sideQuestionSupported && (btwQuestion !== null || bareBtw)) {
      setBtwOpen(true);
      if (btwQuestion !== null) {
        if (!connected || !sideQuestionAvailable) return;
        if (queueEdit) {
          const editedId = queueEdit.id;
          const stashed = queue.cancelEdit();
          queue.remove(editedId);
          restoreStashedDraft(stashed);
        } else {
          liveMainDraftRef.current = '';
          onMainDraft('', draft);
        }
        const targetScope = conversationKey(projectRef.current);
        const restoredDraft = `/btw ${btwQuestion}`;
        void askSideQuestion(btwQuestion).catch(() => {
          if (
            mountedRef.current
            && activeRef.current
            && conversationKey(projectRef.current) === targetScope
            && liveMainDraftRef.current.trim().length === 0
          ) {
            liveMainDraftRef.current = restoredDraft;
            onMainDraftRef.current(restoredDraft, '');
          }
        });
        return;
      }
      if (queueEdit) {
        const editedId = queueEdit.id;
        const stashed = queue.cancelEdit();
        queue.remove(editedId);
        restoreStashedDraft(stashed);
      } else {
        liveMainDraftRef.current = '';
        onMainDraft('', draft);
      }
      window.requestAnimationFrame(() => {
        const btwInput = composerInput.current?.closest('.chat-dock')?.querySelector<HTMLTextAreaElement>('.btw-side-question-input');
        if (btwInput && !btwInput.disabled) btwInput.focus({ preventScroll: true });
      });
      return;
    }
    if (queueEdit) { if (!queueDraftReady) return; const stashed = queue.saveEdit(); restoreStashedDraft(stashed); return; }
    if (running && intent === 'queue') {
      if (onSubmitted) {
        publishToast({ id: 'send-new-conv-busy', message: '当前轮次仍在运行，暂不支持“发送并新开对话”；请等待本轮结束，或直接按 Enter 加入待发送队列。', tone: 'info' });
        return;
      }
      if ((!draft.trim() && !hasReferences) || interactionLocked || command.locked || !queueDraftReady) return;
      queue.add(draft.trim(), coordinatorTurn?.id ?? null, trimmedDraftReferences(references.value, draft)); onMainDraft('', draft); references.clear(references.value); return;
    }
    if (paused && canResumeAndSend) {
      resumeAndSend(onSubmitted);
      return;
    }
    // With no project assistant yet, the first message assembles the team and starts the conversation itself.
    const starts = !project.coordinator && canQuickStart(project);
    if ((!draft.trim() && !hasReferences) || !connected || !(starts || project.available_actions.includes('send')) || command.conflict) return;
    const submittedText = draft; const submittedReferences = references.value;
    const cleanText = draft.trim();
    const message = { text: cleanText, ...messageReferences(submittedReferences, draft) };
    let enrichedMessagePromise: Promise<typeof message> | null = null;
    const resolveMessage = () => (
      enrichedMessagePromise ??= enrichTextWithConversationRefs(cleanText).then(text => ({ ...message, text }))
    );
    const body = { command_id: newId('command'), expected_version: project.version, ...message }; setAction('send'); setRetryNotice('');
    requestScrollToBottom();
    if (starts && quickStartMode === 'fine') {
      const ids = { assemble: newId('command'), select: newId('command'), send: newId('command') };
      command.execute(async () => {
        const outboundMessage = await resolveMessage();
        await apiRef.current.assembleTeam(project.project_id, { command_id: ids.assemble });
        const [fresh, directory] = await Promise.all([apiRef.current.project(project.project_id), apiRef.current.instances(project.project_id)]);
        let version = fresh.version;
        if (!fresh.coordinator) {
          const lead = chooseLead(directory.items);
          if (!lead) throw new ApiError('no_assistant', '还没有可以直接使用的 Agent。请选择一个 Agent，或按指引安装后重新检测。', 409);
          const profile = await apiRef.current.nativeProfile(project.project_id, lead.instance_id);
          if (!profile.configured || !profile.capabilities.fine) {
            return { kind: 'configure' as const, instanceId: lead.instance_id };
          }
          const selected = await apiRef.current.selectCoordinator(project.project_id, {
            command_id: ids.select,
            expected_version: version,
            instance_id: lead.instance_id,
            executor_ids: [],
            mode: 'fine',
          });
          rememberLead(lead.runtime);
          version = selected.version;
        }
        const sent = await apiRef.current.sendMessage(project.project_id, { ...outboundMessage, command_id: ids.send, expected_version: version });
        return { kind: 'sent' as const, project: sent };
      }, result => {
        if (result.kind === 'sent') {
          onMainDraft('', submittedText);
          mainReferences.clear(submittedReferences);
          committed(result.project);
          requestScrollToBottom();
          maybeAutoTitleConversation(cleanText);
          if (onSubmitted) {
            onNavigationLock(false);
            onSubmitted();
          }
        } else {
          refreshQuietly();
          openConfiguration(() => setStarting({ instanceId: result.instanceId }));
        }
      });
      return;
    }
    let quickStartFn: (() => Promise<ProjectSnapshot>) | null = null;
    command.execute(
      starts
        ? async () => {
          await waitForPendingSettingsCommits();
          const outboundMessage = await resolveMessage();
          quickStartFn ??= quickStart(apiRef.current, project.project_id, outboundMessage, project);
          return quickStartFn();
        }
        : async () => {
          await waitForPendingSettingsCommits();
          const outboundMessage = await resolveMessage();
          return retryOnceOnProjectConflict(
            apiRef.current,
            project.project_id,
            () => apiRef.current.sendMessage(project.project_id, { ...body, ...outboundMessage }),
            fresh => {
              if (!fresh.available_actions.includes('send')) return null;
              return () => apiRef.current.sendMessage(fresh.project_id, {
                command_id: newId('command'),
                expected_version: fresh.version,
                ...outboundMessage,
              });
            },
            update,
          );
        },
      next => {
        onMainDraft('', submittedText);
        mainReferences.clear(submittedReferences);
        committed(next);
        requestScrollToBottom();
        maybeAutoTitleConversation(cleanText);
        if (onSubmitted) {
          onNavigationLock(false);
          onSubmitted();
        }
      },
    );
  }
  function handleComposerKeyDownCapture(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.defaultPrevented || event.target !== composerInput.current || messageDraftLocked) return;
    if (
      !event.shiftKey
      && !event.metaKey
      && !event.ctrlKey
      && !event.altKey
      && !event.nativeEvent.isComposing
      && event.keyCode !== 229
      && event.key === 'Enter'
      && (isBareBtwCommand(draft) || parseBtwCommand(draft) !== null)
    ) {
      event.preventDefault();
      event.stopPropagation();
      send();
      return;
    }
    if (queueEdit) return;
    if (composerInput.current?.getAttribute('aria-controls')) return;
    if (!isSendAndNewConversationShortcut({
      key: event.key,
      metaKey: event.metaKey,
      ctrlKey: event.ctrlKey,
      altKey: event.altKey,
      shiftKey: event.shiftKey,
      isComposing: event.nativeEvent.isComposing,
      keyCode: event.keyCode,
    })) return;
    event.preventDefault();
    event.stopPropagation();
    const latestSnippetMessage = [...messages].reverse().find(
      item => item.kind === 'text' && (item.display_text ?? item.text).trim().length > 0,
    );
    const handoff = buildNewConversationHandoffPayload({
      draftText: draft,
      sourceConversationId: project.conversation_id ?? 'default',
      sourceConversationTitle: conversationTitle,
      sourceMessageSnippet: latestSnippetMessage ? (latestSnippetMessage.display_text ?? latestSnippetMessage.text) : undefined,
    });
    send(onCreateConversation ? () => onCreateConversation(handoff ?? undefined) : undefined);
  }
  /** The service offers redelivery only when native non-receipt is known; message identity and all references stay intact. */
  function retryTurn(turnId: string) {
    if (interactionLocked || command.locked || command.conflict || !connected || !project.available_actions.includes('send')) return;
    if (!feed.feed.turns[turnId]?.redeliverable) return;
    setAction('send');
    setRetryNotice('');
    requestScrollToBottom();
    command.execute(() => apiRef.current.redeliverTurn(project.project_id, turnId, { command_id: newId('command'), expected_version: project.version }), next => { committed(next); requestScrollToBottom(); });
  }
  function queueCurrentNext(messageId: string) {
    if (interactionLocked || command.locked || command.conflict || !connected) return;
    const message = feed.feed.messages[messageId];
    if (!message?.current_delivery?.can_send_next) return;
    const body = { command_id: newId('command'), expected_version: project.version };
    setAction('send');
    requestScrollToBottom();
    command.execute(() => apiRef.current.queueCurrentMessageNext(project.project_id, messageId, body), next => { committed(next); requestScrollToBottom(); });
  }
  function sendQueued(item: QueuedDraft, scrollOnSend = false) {
    if (!queueReady || queueFlight.current || command.locked || command.conflict || queueEdit) return;
    const queuedBtwQuestion = parseBtwCommand(item.text);
    if (isBareBtwCommand(item.text) || queuedBtwQuestion !== null) {
      if (item.request) queue.rejected(item.id);
      queue.remove(item.id);
      setBtwOpen(true);
      if (queuedBtwQuestion !== null && connected && sideQuestionAvailable) {
        void askSideQuestion(queuedBtwQuestion).catch(() => undefined);
      }
      return;
    }
    queueFlight.current = true; setQueueSending(item.id); setAction('send');
    const body = item.request ?? { command_id: newId('command'), expected_version: project.version, text: item.text, ...messageReferences(item.references, item.text) };
    setRetryNotice('');
    if (scrollOnSend) requestScrollToBottom();
    command.execute(async () => {
      await waitForPendingSettingsCommits();
      try { await queue.prepare(item.id, body); }
      catch { throw new ApiError('queue_draft_not_saved', '这条排队内容尚未保存到本机，还没有发送。请处理草稿保存状态后继续队列。', 422); }
      return retryOnceOnProjectConflict(
        apiRef.current,
        project.project_id,
        () => apiRef.current.sendMessage(project.project_id, body),
        fresh => {
          if (!fresh.available_actions.includes('send')) return null;
          return () => apiRef.current.sendMessage(fresh.project_id, {
            ...body,
            command_id: newId('command'),
            expected_version: fresh.version,
          });
        },
        update,
      );
    }, next => {
      queue.submitted(item.id, body.command_id); queueFlight.current = false; setQueueSending(null); committed(next);
      if (scrollOnSend) requestScrollToBottom();
      maybeAutoTitleConversation(item.text);
    });
  }
  function steerQueued(item: QueuedDraft) {
    if (!running || !project.current_turn_target || !queueContextReady || queueFlight.current || command.locked || command.conflict || queueEdit || item.request) return;
    const queuedBtwQuestion = parseBtwCommand(item.text);
    if (isBareBtwCommand(item.text) || queuedBtwQuestion !== null) {
      queue.remove(item.id);
      setBtwOpen(true);
      if (queuedBtwQuestion !== null && connected && sideQuestionAvailable) {
        void askSideQuestion(queuedBtwQuestion).catch(() => undefined);
      }
      return;
    }
    queueFlight.current = true; setQueueSending(item.id); setAction('send');
    const body = {
      command_id: newId('command'),
      expected_version: project.version,
      text: item.text,
      ...messageReferences(item.references, item.text),
      timing: 'current' as const,
      current_turn: project.current_turn_target,
    };
    setRetryNotice('');
    requestScrollToBottom();
    command.execute(async () => {
      await waitForPendingSettingsCommits();
      try { await queue.prepare(item.id, body); }
      catch { throw new ApiError('queue_draft_not_saved', '这条排队内容尚未保存到本机，还没有发送。请处理草稿保存状态后继续队列。', 422); }
      return retryOnceOnProjectConflict(
        apiRef.current,
        project.project_id,
        () => apiRef.current.sendMessage(project.project_id, body),
        fresh => {
          if (!fresh.available_actions.includes('send')) return null;
          return () => apiRef.current.sendMessage(fresh.project_id, {
            ...body,
            command_id: newId('command'),
            expected_version: fresh.version,
          });
        },
        update,
      );
    }, next => {
      queue.submitted(item.id, body.command_id); queueFlight.current = false; setQueueSending(null); committed(next);
      requestScrollToBottom();
      maybeAutoTitleConversation(item.text);
    });
  }
  function editQueued(item: QueuedDraft) {
    if (command.locked || queueEdit || item.request || !queueDraftReady) return;
    const hasMainRefs = mainReferences.value.evidence.length > 0
      || mainReferences.value.resources.length > 0
      || !!mainReferences.value.files?.length
      || !!mainReferences.value.members?.length;
    queue.beginEdit(
      item.id,
      mainDraft.length > 0 || hasMainRefs
        ? { text: mainDraft, ...(hasMainRefs ? { references: mainReferences.value } : {}) }
        : null,
    );
  }
  function cancelQueueEdit() {
    const stashed = queue.cancelEdit();
    restoreStashedDraft(stashed);
  }
  function prepareContinuation() {
    if (!draft.trim()) { draftTouchedRef.current = true; onDraft('请从刚才停止的位置继续，先核对已完成的工作与已有结果。'); }
    composerInput.current?.focus();
  }
  const [attaching, setAttaching] = useState(false); const [attachError, setAttachError] = useState('');
  /**
   * Saves what the user pasted, dropped or picked in the Project's attachments folder and names each path in the draft,
   * so the coordinator (and any executor it passes the path to) reads the file with its own tools.
   */
  async function attachFiles(files: File[]) {
    if (attaching || !connected) return;
    setAttaching(true); setAttachError('');
    const saved: Array<{ path: string; bytes: number; mime?: string; previewUrl?: string }> = [];
    const failed: string[] = [];
    for (const [index, file] of files.entries()) {
      // A pasted screenshot arrives as "image.png"; a time-based name keeps several of them apart and readable.
      const stamp = new Date().toTimeString().slice(0, 8).replace(/:/g, '');
      const name = /^image\.(png|jpe?g|gif|webp)$/i.test(file.name) ? `粘贴-${stamp}${files.length > 1 ? `-${index + 1}` : ''}.${file.name.split('.').pop()}` : file.name || `附件-${stamp}`;
      try {
        const uploaded = await api.uploadAttachment(project.project_id, file, name);
        const mime = file.type || undefined;
        const previewUrl = attachmentMountedRef.current && isImageAttachment(uploaded.path, mime)
          ? URL.createObjectURL(file)
          : undefined;
        saved.push({ path: uploaded.path, bytes: uploaded.bytes ?? file.size, mime, previewUrl });
      }
      catch (reason) { failed.push(`${name}（${asApiError(reason).message}）`); }
    }
    if (!attachmentMountedRef.current) {
      for (const item of saved) {
        if (item.previewUrl) URL.revokeObjectURL(item.previewUrl);
      }
      return;
    }
    setAttaching(false);
    const metaUpdates: Record<string, LocalAttachmentMeta> = {};
    for (const item of saved) {
      if (!references.addFile({ path: item.path })) {
        if (item.previewUrl) URL.revokeObjectURL(item.previewUrl);
        failed.push(`${item.path}（已保存，引用达到 16 个；可在文件搜索中找到它）`);
      } else {
        metaUpdates[item.path.replace(/\\/g, '/')] = { bytes: item.bytes, mime: item.mime, previewUrl: item.previewUrl };
      }
    }
    if (Object.keys(metaUpdates).length > 0) {
      setAttachmentMeta(previous => {
        const next = { ...previous };
        for (const [key, value] of Object.entries(metaUpdates)) {
          const oldUrl = next[key]?.previewUrl;
          if (oldUrl && oldUrl !== value.previewUrl) URL.revokeObjectURL(oldUrl);
          next[key] = value;
        }
        return next;
      });
    }
    if (failed.length) setAttachError(`未能保存：${failed.join('、')}`);
  }
  useEffect(() => {
    if (!visible) return;
    return registerDesktopDropContext({
      projectId: project.project_id,
      workspace: project.workspace,
      canAttachFiles: connected && !interactionLocked,
    });
  }, [visible, project.project_id, project.workspace, connected, interactionLocked]);
  const handleDesktopDropFiles = useLatest((detail: DesktopDropFilesResult) => {
    if (!visible || !connected || interactionLocked) return;
    const paths = [...detail.workspaceFiles, ...detail.uploaded];
    let added = 0;
    let overflow = 0;
    const addedPaths: string[] = [];
    for (const path of paths) {
      if (references.addFile({ path })) {
        added += 1;
        addedPaths.push(path);
      } else {
        overflow += 1;
      }
    }
    for (const relPath of addedPaths) {
      if (!isImageAttachment(relPath)) continue;
      const pathKey = relPath.replace(/\\/g, '/');
      void apiRef.current.workspaceFile(project.project_id, relPath).then(snap => {
        const previewUrl = URL.createObjectURL(snap.blob);
        if (!attachmentMountedRef.current || !activeAttachmentPathsRef.current.has(pathKey)) {
          URL.revokeObjectURL(previewUrl);
          return;
        }
        const parsedBytes = Number(snap.byte_length);
        setAttachmentMeta(current => {
          const previousUrl = current[pathKey]?.previewUrl;
          if (previousUrl && previousUrl !== previewUrl) URL.revokeObjectURL(previousUrl);
          return {
            ...current,
            [pathKey]: {
              bytes: Number.isFinite(parsedBytes) && parsedBytes > 0 ? parsedBytes : snap.blob.size,
              mime: snap.media_type || current[pathKey]?.mime,
              previewUrl,
            },
          };
        });
      }).catch(() => undefined);
    }
    const errorMessages = detail.errors.map(err => (err.name ? `${err.name}（${err.message}）` : err.message));
    if (overflow > 0) {
      errorMessages.push(`有 ${overflow} 个文件超出每条消息最多引用 16 个文件的限制`);
    }
    if (added > 0) {
      publishToast({
        message: added === 1 ? '已将拖入的文件附加到当前对话' : `已将 ${added} 个拖入的文件附加到当前对话`,
        tone: 'success',
        durationMs: 2400,
      });
      window.requestAnimationFrame(() => {
        const input = composerInput.current;
        if (input && !input.disabled && !input.closest('[hidden], [inert]')) input.focus({ preventScroll: true });
      });
    }
    if (errorMessages.length > 0) {
      const text = `部分文件未能附加：${errorMessages.join('、')}`;
      setAttachError(text);
      publishToast({ id: 'desktop-drop-files-error', message: text, tone: 'error', durationMs: 4200 });
    }
  });
  useEffect(() => {
    const onDropFiles = (event: Event) => {
      const detail = (event as CustomEvent<DesktopDropFilesResult>).detail;
      if (detail) handleDesktopDropFiles.current(detail);
    };
    window.addEventListener(DESKTOP_DROP_FILES, onDropFiles);
    return () => window.removeEventListener(DESKTOP_DROP_FILES, onDropFiles);
  }, [handleDesktopDropFiles]);
  /** An @ pick: the text gets `@label `, the draft records the member, both restore with the private draft. */
  function pickMember(member: TeamMember, text: string, source: { start: number; end: number }) {
    if (!references.addMember({ instance_id: member.instance_id, label: member.label, source }, text, draft)) { setAttachError('每条消息最多点名 16 位成员。'); return false; }
    draftTouchedRef.current = true;
    onDraft(text); return true;
  }
  function pickFile(file: WorkspaceFileMatch, text: string) {
    if (!references.addFile({ path: file.path, ...(file.line ? { line: file.line } : {}), ...(file.end_line ? { end_line: file.end_line } : {}) })) { setAttachError('每条消息最多引用 16 个文件。'); return false; }
    draftTouchedRef.current = true;
    references.pruneMembers(text, draft); onDraft(text); return true;
  }
  /** Native editing retains its undo behavior while structural names keep their exact text source. */
  function editDraft(text: string, edit?: ComposerTextEdit) {
    draftTouchedRef.current = true;
    if (!queueEdit) liveMainDraftRef.current = text;
    references.pruneMembers(text, draft, edit);
    onDraft(text);
  }
  const slashOwner = conversationKey(project);
  const [slashState, setSlashState] = useState<SlashResourceState>(() => ({
    owner: slashOwner,
    status: 'idle',
    items: null,
    builtinSkills: [],
    builtinMcps: [],
    localResources: [],
  }));
  const slashStateRef = useLatest(slashState);
  const slashFlight = useRef<string | null>(null);
  useEffect(() => {
    if (!connected) {
      slashFlight.current = null;
      setSlashState(prev => (prev.status === 'error'
        ? { owner: slashOwner, status: 'idle', items: null, builtinSkills: [], builtinMcps: [], localResources: [] }
        : prev));
    }
  }, [connected, slashOwner]);
  const loadSlashResources = useCallback(() => {
    if (!connected) return;
    const current = slashStateRef.current;
    if (current.owner === slashOwner && (current.status === 'ready' || current.status === 'loading' || current.status === 'error')) return;
    if (slashFlight.current === slashOwner) return;
    const targetOwner = slashOwner;
    slashFlight.current = targetOwner;
    setSlashState({
      owner: targetOwner,
      status: 'loading',
      items: null,
      builtinSkills: [],
      builtinMcps: [],
      localResources: [],
    });
    void Promise.all([
      readResourceSnapshot(
        () => apiRef.current.resources(),
        () => slashFlight.current !== targetOwner || !activeRef.current,
      ).catch(() => null),
      apiRef.current.builtinResources().catch(() => null),
      apiRef.current.localResources().catch(() => null),
    ])
      .then(([savedResult, builtinCatalog, localInventory]) => {
        if (slashFlight.current !== targetOwner || !activeRef.current) return;
        if (!savedResult && !builtinCatalog && !localInventory) {
          setSlashState({
            owner: targetOwner,
            status: 'error',
            items: null,
            builtinSkills: [],
            builtinMcps: [],
            localResources: [],
          });
          return;
        }
        const builtinSkills: ToolboxBuiltinSkill[] = (builtinCatalog?.skills ?? [])
          .filter(skill => skill.offered !== false)
          .map(skill => ({
            id: skill.id,
            name: skill.title || skill.name,
            description: skill.summary || skill.description,
            category: skill.category,
          }));
        const builtinMcps: ToolboxBuiltinMcp[] = (builtinCatalog?.mcp ?? []).map(mcp => ({
          id: mcp.id,
          name: mcp.name,
          description: mcp.description,
        }));
        const localResources: ToolboxLocalResource[] = (localInventory?.items ?? [])
          .filter(item => item.state !== 'disabled')
          .map(item => ({
            local_id: item.local_id,
            kind: item.kind,
            name: item.name,
            description: item.description,
            source_label: item.sources[0]?.label,
          }));
        setSlashState({
          owner: targetOwner,
          status: 'ready',
          items: savedResult?.items ?? [],
          builtinSkills,
          builtinMcps,
          localResources,
        });
      })
      .catch(() => {
        if (slashFlight.current === targetOwner && activeRef.current) {
          setSlashState({
            owner: targetOwner,
            status: 'error',
            items: null,
            builtinSkills: [],
            builtinMcps: [],
            localResources: [],
          });
        }
      })
      .finally(() => {
        if (slashFlight.current === targetOwner) slashFlight.current = null;
      });
  }, [activeRef, apiRef, connected, slashOwner, slashStateRef]);
  const activeSlash = slashState.owner === slashOwner ? slashState : null;
  function handlePickBuiltinOrLocalResource(item: ToolboxBuiltinOrLocalSelection) {
    if (!active || !visible || interactionLocked) {
      setAttachError('当前对话暂不可编辑，请稍后再选择资源。');
      return;
    }
    const kindLabel = item.kind === 'skill' ? '技能' : 'MCP';
    const sourceLabel = item.source === 'builtin' ? '内置' : '本机';
    const snippet = item.kind === 'skill'
      ? `请按需使用${sourceLabel}技能「${item.name}」`
      : `请使用${sourceLabel} MCP「${item.name}」`;
    const err = insertMessageDraft(snippet, false);
    if (err) {
      setAttachError(err);
      return;
    }
    publishToast({
      id: 'toolbox-resource-picked',
      message: `已将${sourceLabel}${kindLabel}「${item.name}」加入输入框`,
      tone: 'success',
      durationMs: 2200,
    });
  }
  const [toolboxMaterials, setToolboxMaterials] = useState<ToolboxMaterialsState>(() => ({
    owner: slashOwner,
    status: 'idle',
    items: [],
    publishedItems: [],
    rawById: {},
    fetchedAt: 0,
  }));
  const toolboxMaterialsRef = useLatest(toolboxMaterials);
  const toolboxMaterialsFlight = useRef<string | null>(null);
  useEffect(() => {
    if (!connected) {
      toolboxMaterialsFlight.current = null;
      setToolboxMaterials(prev => (prev.status === 'error'
        ? { owner: slashOwner, status: 'idle', items: [], publishedItems: [], rawById: {}, fetchedAt: 0 }
        : prev));
    }
  }, [connected, slashOwner]);
  const loadToolboxMaterials = useCallback(() => {
    if (!connected) return;
    const current = toolboxMaterialsRef.current;
    if (current.owner === slashOwner && (current.status === 'loading' || (current.status === 'ready' && Date.now() - current.fetchedAt < 5000))) return;
    if (toolboxMaterialsFlight.current === slashOwner) return;
    const targetOwner = slashOwner;
    const targetProjectId = project.project_id;
    const targetConversationId = project.conversation_id;
    toolboxMaterialsFlight.current = targetOwner;
    setToolboxMaterials(prev => (prev.owner === targetOwner
      ? { ...prev, status: 'loading', error: undefined }
      : { owner: targetOwner, status: 'loading', items: [], publishedItems: [], rawById: {}, fetchedAt: 0 }));
    void Promise.all([
      apiRef.current.materials(targetProjectId, undefined, 40),
      targetConversationId
        ? apiRef.current.publishedMaterials(targetProjectId).catch(() => null)
        : Promise.resolve(null),
    ])
      .then(([page, publishedPage]) => {
        if (toolboxMaterialsFlight.current !== targetOwner || !activeRef.current) return;
        const rawById: Record<string, MaterialView> = {};
        const items = page.items.map(mat => {
          rawById[mat.material_id] = mat;
          return toToolboxMaterialItem(mat);
        });
        const publishedItems = (publishedPage?.items ?? [])
          .filter(pub => !targetConversationId || pub.source_conversation_id !== targetConversationId)
          .slice(0, 20)
          .map(toToolboxPublishedItem);
        setToolboxMaterials({
          owner: targetOwner,
          status: 'ready',
          items,
          publishedItems,
          rawById,
          fetchedAt: Date.now(),
        });
      })
      .catch(error => {
        if (toolboxMaterialsFlight.current === targetOwner && activeRef.current) {
          setToolboxMaterials(prev => ({
            owner: targetOwner,
            status: 'error',
            items: prev.owner === targetOwner ? prev.items : [],
            publishedItems: prev.owner === targetOwner ? prev.publishedItems : [],
            rawById: prev.owner === targetOwner ? prev.rawById : {},
            fetchedAt: prev.owner === targetOwner ? prev.fetchedAt : 0,
            error: asApiError(error).message,
          }));
        }
      })
      .finally(() => {
        if (toolboxMaterialsFlight.current === targetOwner) toolboxMaterialsFlight.current = null;
      });
  }, [activeRef, apiRef, connected, project.conversation_id, project.project_id, slashOwner, toolboxMaterialsRef]);
  const activeToolboxMaterials = toolboxMaterials.owner === slashOwner ? toolboxMaterials : null;
  async function pickToolboxMaterial(item: ToolboxMaterialItem) {
    const raw = toolboxMaterialsRef.current.owner === slashOwner ? toolboxMaterialsRef.current.rawById[item.id] : undefined;
    const version = raw?.version ?? String(item.version);
    const ref: MaterialRef = { material_id: item.id, version };
    if (item.kind === 'text' || item.kind === 'markdown') {
      if (!connected || interactionLocked || command.locked) {
        publishToast({ id: 'toolbox-material-locked', message: '当前暂不可引用该资料，请稍后再试。', tone: 'info' });
        return;
      }
      try {
        const excerpt = await apiRef.current.materialTextExcerpt(project.project_id, item.id, version, { range: { start_line: 1, end_line: null } });
        if (!activeRef.current || excerpt.reference.owner.project_id !== project.project_id || excerpt.reference.owner.conversation_id !== (project.conversation_id ?? 'default')) return;
        const added = references.add({ reference: excerpt.reference, title: item.title, preview: excerpt.text });
        if (added) {
          publishToast({ id: 'toolbox-material-cited', message: `已引用资料「${item.title}」`, tone: 'success' });
          window.requestAnimationFrame(() => {
            const input = composerInput.current;
            if (input && !input.disabled && !input.closest('[hidden], [inert]')) input.focus({ preventScroll: true });
          });
          return;
        }
        publishToast({ id: 'toolbox-material-limit', message: '每条消息最多引用 8 条资料片段，已为你打开该资料。', tone: 'info' });
      } catch (error) {
        publishToast({ id: 'toolbox-material-excerpt-error', message: `未能直接提取「${item.title}」片段（${asApiError(error).message}），已打开资料查看。`, tone: 'info' });
      }
      if (onPinnedMaterial) pinMaterial(ref);
      else openMaterials(ref);
      return;
    }
    if (onPinnedMaterial) pinMaterial(ref);
    else openMaterials(ref);
  }
  const toolboxMaterialsProp: ComposerToolboxMaterials = {
    items: activeToolboxMaterials?.items ?? [],
    publishedItems: activeToolboxMaterials?.publishedItems ?? [],
    status: activeToolboxMaterials?.status ?? 'idle',
    error: activeToolboxMaterials?.error,
    onOpen: loadToolboxMaterials,
    onPickMaterial: item => { void pickToolboxMaterial(item); },
    onOpenSharedImport: project.conversation_id ? () => openInspector('shared') : undefined,
  };
  function openResources(range?: { start: number; end: number }) { setResourcePicker({ range, anchor: document.activeElement as HTMLElement | null }); }
  function insertResource(selection: ResourceSelection, explicitRange?: { start: number; end: number }): ResourceSelectionResult {
    if (!active || !visible || interactionLocked) return { error: '当前对话暂不可编辑，资源仍保留，可稍后继续选择。' };
    if (selection.reference && !references.addResource(selection.reference)) return { error: '每条消息最多附 16 个资源提议。请返回草稿移除一项后再添加。' };
    const range = explicitRange ?? resourcePicker?.range;
    draftTouchedRef.current = true;
    onDraft(insertResourceDraft(draft, selection, range));
    if (!explicitRange) {
      resourceDraftFocus.current = true;
      setResourcePicker(null);
    }
  }
  function control(value: 'pause' | 'resume' | 'stop', scope: ControlScope = { kind: 'project' }) {
    const allowed = value === 'stop' ? scope.kind === 'project' ? project.available_actions.includes('stop') || project.stoppable_scopes.length > 0 : project.stoppable_scopes.some(item => item.kind === scope.kind) : project.available_actions.includes(value);
    if (!connected || !allowed || (value === 'resume' && project.handoff_pending) || controlCommand.locked || controlCommand.conflict) return;
    if (value === 'stop') queue.pause('已请求停止；核对已有结果后可继续队列。');
    setControlAction(value);
    const body = { command_id: newId('command'), expected_version: project.version, action: value, scope };
    controlCommand.execute(
      () => retryOnceOnProjectConflict(
        apiRef.current,
        project.project_id,
        () => apiRef.current.controlProject(project.project_id, body),
        fresh => {
          const freshAllowed = value === 'stop'
            ? scope.kind === 'project'
              ? fresh.available_actions.includes('stop') || fresh.stoppable_scopes.length > 0
              : fresh.stoppable_scopes.some(item => item.kind === scope.kind)
            : fresh.available_actions.includes(value);
          if (!freshAllowed || (value === 'resume' && fresh.handoff_pending)) return null;
          return () => apiRef.current.controlProject(fresh.project_id, {
            command_id: newId('command'),
            expected_version: fresh.version,
            action: value,
            scope,
          });
        },
        update,
      ),
      next => { setConfirmProjectStop(false); committed(next); },
    );
  }
  function submitAnswer(cancel = false, retry = false) {
    if (!question || !connected || command.locked || command.conflict || !questionDraftReady && !cancel && !retry) return;
    const current = project.question_history.find(item => item.id === question.id) ?? project.pending_questions.find(item => item.id === question.id);
    if (!current || current.closed_reason) return;
    if (retry ? current.native?.response_delivery !== 'not_queued' : !project.pending_questions.some(item => item.id === question.id && item.answer === null)) return;
    const activeAttachments = questionAttachmentsRef.current[question.id] ?? [];
    if (!cancel && !retry && activeAttachments.some(item => item.status === 'uploading' || item.status === 'error')) return;
    const readyAttachmentPaths = !cancel && !retry
      ? activeAttachments.filter(item => item.status === 'ready' && !!item.path).map(item => item.path!)
      : [];
    const baseText = retry ? current.answer ?? '' : current.native ? answer : answer.trim();
    const attachmentBlock = readyAttachmentPaths.length > 0 && (!current.native || current.native.input.kind === 'input')
      ? `附件路径：\n${readyAttachmentPaths.map(path => `- ${path}`).join('\n')}`
      : '';
    const text = attachmentBlock ? (baseText ? `${baseText}\n\n${attachmentBlock}` : attachmentBlock) : baseText;
    if (!cancel && !current.native && !text) return;
    if (cancel && !current.native) return;
    const target = question.id; const submittedDraft = questionDrafts[target]; const body = (cancel || (retry && current.native?.cancelled)) ? { command_id: newId('command'), cancel: true as const } : { command_id: newId('command'), text }; setAction('answer');
    requestScrollToBottom();
    command.execute(() => apiRef.current.answer(project.project_id, target, body), next => { setQuestion(null); questionMemory.submitted(target, submittedDraft); clearQuestionAttachments(target); committed(next); requestScrollToBottom(); composerInput.current?.focus(); });
  }
  function openQuestion(id: string) {
    if (interactionLocked || command.locked || controlCommand.locked) return;
    const item = project.pending_questions.find(value => value.id === id && value.answer === null && !value.closed_reason) ?? project.question_history.find(value => value.id === id);
    if (item) {
      attentionFocusPending.current = false;
      command.clear(); questionOpener.current = document.activeElement as HTMLElement | null;
      const inline = !otherDialogOpen && !document.querySelector('[role="dialog"][aria-modal="true"]') && item.answer === null && !item.closed_reason;
      setQuestionOrigin('manual'); setInlineQuestion(inline);
      if (inline) { setSideView('collaboration'); setLocalDraftFocusRequest(value => value + 1); collaboration.closeOverlay(); setQuestionFocusRequest(value => value + 1); }
      setQuestion(item);
    }
  }
  function closeQuestion() {
    if (command.locked) return;
    const target = question?.id; if (target) questionMemory.collapse(target);
    setQuestion(null); command.clear();
    window.requestAnimationFrame(() => {
      const entry = [...(composerInput.current?.closest('.chat-main')?.querySelectorAll<HTMLButtonElement>('[data-question-id]') ?? [])].find(button => button.dataset.questionId === target);
      (questionOpener.current?.isConnected ? questionOpener.current : entry ?? composerInput.current)?.focus({ preventScroll: true });
    });
  }
  function openTask(taskId?: string, runId?: string) {
    if (interactionLocked || contextLocked) return;
    if (!taskId) { onTaskManagement(); return; }
    setTaskTarget({ taskId, runId }); openInspector('task');
  }
  function openWorker(card: WorkerCard, runId: string | null = null) {
    if (interactionLocked || contextLocked) return;
    if (!runId && !card.run_id) { openTask(card.task_id); return; }
    setOpenWorkerIds(current => (current.includes(card.task_id) ? current : [...current, card.task_id]));
    setWorkerRun(runId); setWorker(card); openInspector('worker');
  }
  function closeWorkerTab(taskId: string) {
    if (interactionLocked || contextLocked) return;
    const liveIds = openWorkerIds.filter(id => workers.some(item => item.task_id === id) || id === worker?.task_id);
    if (worker && !liveIds.includes(worker.task_id)) liveIds.push(worker.task_id);
    const currentIndex = liveIds.indexOf(taskId);
    const remainingIds = liveIds.filter(id => id !== taskId);
    setOpenWorkerIds(remainingIds);
    if (worker?.task_id !== taskId) return;
    const nextId = remainingIds[currentIndex] ?? remainingIds[currentIndex - 1] ?? null;
    const nextCard = nextId ? workers.find(item => item.task_id === nextId) ?? null : null;
    if (nextCard) {
      setWorkerRun(null);
      setWorker(nextCard);
    } else {
      setWorkerRun(null);
      setWorker(null);
      if (inspectorView === 'worker') closeInspector();
    }
  }
  function closeCompletedWorkerTabs() {
    if (interactionLocked || contextLocked) return;
    const isFinished = (card: WorkerCard | undefined) =>
      Boolean(card && (card.status === 'completed' || card.stage?.stage === 'done' || card.status === 'failed' || card.exit === 'succeeded' || card.exit === 'failed'));
    const liveIds = openWorkerIds.filter(id => workers.some(item => item.task_id === id) || id === worker?.task_id);
    if (worker && !liveIds.includes(worker.task_id)) liveIds.push(worker.task_id);
    const remainingIds = liveIds.filter(id => !isFinished(workers.find(item => item.task_id === id)));
    setOpenWorkerIds(remainingIds);
    if (worker && !remainingIds.includes(worker.task_id)) {
      const nextCard = remainingIds[0] ? workers.find(item => item.task_id === remainingIds[0]) ?? null : null;
      if (nextCard) {
        setWorkerRun(null);
        setWorker(nextCard);
      } else {
        setWorkerRun(null);
        setWorker(null);
        if (inspectorView === 'worker') closeInspector();
      }
    }
  }
  /** Task links retain their exact historical Run, without replacing it with the latest attempt. */
  function openTaskRecord(taskId: string, runId?: string | null) {
    openTask(taskId, runId ?? undefined);
  }
  /** "查看运行过程": the run view of exactly that Run, preselected in its task's detail. */
  function openRun(taskId: string, runId: string) {
    if (interactionLocked) return;
    const card = workers.find(item => item.task_id === taskId);
    if (card) openWorker(card, runId); else openTask(taskId, runId);
  }
  /** Transcript approval markers only open the existing dialog, with the same guards as the sidebar entry. */
  function openApproval(id: string) {
    const item = project.pending_approvals.find(value => value.id === id);
    if (!item || !connected || command.locked) return;
    command.clear(); setApproval(item);
  }
  /** Context card: the primary action of a worker that waits on the user reuses the existing entry (approval, question, worker detail). */
  function resolveWorkerAttention(card: WorkerCard) {
    const approvalItem = project.pending_approvals.find(item => item.task_id === card.task_id && !item.recorded_decision);
    if (approvalItem) { openApproval(approvalItem.id); return; }
    const questionItem = project.pending_questions.find(item => item.task_id === card.task_id && item.answer === null && !item.closed_reason);
    if (questionItem) { openQuestion(questionItem.id); return; }
    openWorker(card);
  }
  async function decideInlineApproval(item: Approval, decision: 'allow' | 'deny', reason?: string) {
    if (!connected || interactionLocked || command.locked || controlCommand.locked) {
      throw new ApiError('unavailable', '当前暂不可提交权限决定，请稍后重试。', 409);
    }
    if (
      decision === 'allow'
      && (
        item.allow_available === false
        || Boolean(item.plan_blocker)
        || item.execution_preview?.available === false
        || (item.execution_preview?.blockers?.length ?? 0) > 0
        || (item.dispatch_preview?.blockers?.length ?? 0) > 0
        || item.kind === 'plan'
        || Boolean(item.proposed_plan)
        || Boolean(item.fine_domains)
        || Boolean(item.fine_preapproval)
        || item.requirements?.fine_rules?.mode === 'task_approved'
      )
    ) {
      throw new ApiError('approval_detail_required', '当前请求需在审批详情中核对前置检查或配置，请点击「查看详情」处理。', 409);
    }
    const expectedConfiguration = item.execution_preview?.expected_configuration ?? item.proposed_configuration;
    const body: ApprovalWrite = {
      command_id: newId('command'),
      decision,
      ...(decision === 'deny' && reason ? { reason } : {}),
      ...(decision === 'allow' && expectedConfiguration ? { expected_configuration: expectedConfiguration } : {}),
      ...(decision === 'allow' && item.proposed_selection ? { expected_selection: item.proposed_selection } : {}),
    };
    const next = await apiRef.current.decide(project.project_id, item.id, body);
    committed(next);
    publishToast({ id: 'inline-approval', message: decision === 'allow' ? '已批准执行权限' : '已拒绝执行权限', tone: decision === 'allow' ? 'success' : 'info' });
  }
  async function answerTrayQuestion(item: PendingQuestion, text: string) {
    if (!connected || interactionLocked || command.locked || controlCommand.locked) {
      throw new ApiError('unavailable', '当前暂不可提交问题答复，请稍后重试。', 409);
    }
    const trimmed = text.trim();
    if (!trimmed) {
      throw new ApiError('invalid', '请输入答复内容后再发送。', 400);
    }
    const next = await apiRef.current.answer(project.project_id, item.id, {
      command_id: newId('command'),
      text: trimmed,
    });
    if (question?.id === item.id) setQuestion(null);
    questionMemory.clear(item.id);
    clearQuestionAttachments(item.id);
    committed(next);
    publishToast({ id: 'tray-question-answer', message: '已提交问题答复', tone: 'success' });
  }
  const unauthorized = !project.authorization.native_config || !project.authorization.model_calls;
  const readiness = chatReadiness(project, coordinator);
  const disabledReason = !active ? serviceEnded ? '后台已结束，草稿保留。' : '后台退出流程已启动；草稿保留，不能继续发送。' : initializing ? '正在载入对话与团队…' : interactionLocked ? '先完成当前对话操作，再继续发送；草稿会保留。' : !connected ? '连接中断，草稿已保留。重连后再继续。' : project.handoff_pending ? '主控交接未完成，请先恢复交接。' : !project.coordinator ? canQuickStart(project) ? undefined : '先选择主控。' : project.recovery ? '主控会话待核对，请先查看恢复要求。' : readiness ? readiness.reason : project.status === 'paused' ? `${project.conversation_id ? '此对话' : '项目'}已暂停；恢复后才会继续投递。` : !project.available_actions.includes('send') ? `当前${project.conversation_id ? '对话' : '项目'}暂不能发送，请检查模式、授权或待处理请求。` : undefined;
  const messages = useMemo(() => Object.values(feed.feed.messages).sort((left, right) => compareDecimal(left.sequence, right.sequence)), [feed.feed.messages]);
  const citedEvidence = useMemo(() => messages.flatMap(message => message.evidence_refs ?? []), [messages]);
  useEffect(() => {
    if (!connected || !project.conversation_id) return;
    const isScratch = Boolean(project.is_scratch);
    const isDefaultConversation =
      project.conversation_id === 'default' ||
      (Boolean(project.default_conversation_id) && project.conversation_id === project.default_conversation_id);
    if (!shouldAutoTitleConversation(project.conversation_name, isDefaultConversation, { isScratch })) return;
    const firstUserMessage = messages.find(
      item => item.author === 'user' && item.kind === 'text' && (item.display_text ?? item.text).trim().length > 0,
    );
    if (!firstUserMessage) return;
    maybeAutoTitleConversation(firstUserMessage.display_text ?? firstUserMessage.text);
  }, [
    connected,
    project.project_id,
    project.conversation_id,
    project.conversation_name,
    project.default_conversation_id,
    project.is_scratch,
    messages,
  ]);
  // A conversation its first message will start runs in the chosen start mode (defaults to automatic).
  const startMode = !project.coordinator && canQuickStart(project) ? quickStartMode : project.mode;
  const readyRuntimes = useMemo<ReadyRuntimeOption[]>(() => runtimeOptions
    .filter(item => item.roles.includes('coordinator') && item.launch.state !== 'blocked')
    .map(item => ({
      runtime: item.runtime,
      label: item.display_name,
      installed: item.detection.status === 'found',
      experimental: !item.launch.verified,
    })), [runtimeOptions]);
  const readyAgents = useMemo<ReadyAgentChip[]>(() => readyRuntimes
    .filter(item => item.installed)
    .map(item => ({
      runtime: item.runtime,
      label: item.label,
      experimental: item.experimental,
      selected: coordinator ? coordinator.runtime === item.runtime : preferredQuickRuntime === item.runtime,
    })), [readyRuntimes, coordinator, preferredQuickRuntime]);
  function selectReadyRuntime(runtime: string) {
    setPreferredQuickRuntime(runtime);
    rememberLead(runtime);
    setAgentPicker(false);
    setUnifiedPicker(null);
    const runtimeOption = runtimeOptions.find(item => item.runtime === runtime);
    if (runtimeOption && runtimeOption.detection.status !== 'found') {
      setInstallDetectionError(undefined);
      setInstallGuideRuntime(runtime);
      return;
    }
    if (!connected || interactionLocked || command.locked || controlCommand.locked) return;
    if (project.coordinator && coordinator?.runtime === runtime && coordinator.availability === 'available') {
      composerInput.current?.focus();
      return;
    }
    const desiredMode: 'automatic' | 'fine' = !project.coordinator && canQuickStart(project) ? quickStartMode : project.mode;
    const ids = { enable: newId('command'), select: newId('command') };
    let enabledInstance: AgentInstance | null = null;
    let modeUnavailable = false;
    const fence = switchFence.current;
    const switchGeneration = fence.advanceGeneration();
    setAction(null);
    command.execute(async () => {
      const switchToken = fence.issueToken();
      if (!activeRef.current || fence.generation !== switchGeneration) return null;
      if (!enabledInstance) {
        const enabled = await apiRef.current.enableTeamRuntime(project.project_id, {
          command_id: ids.enable,
          runtime,
        });
        if (!activeRef.current || !fence.isCurrent(switchToken)) return null;
        enabledInstance = enabled.instance;
      }
      if (desiredMode === 'fine') {
        const profile = await apiRef.current.nativeProfile(project.project_id, enabledInstance.instance_id).catch(() => null);
        if (!activeRef.current || !fence.isCurrent(switchToken)) return null;
        modeUnavailable = profile?.capabilities.fine !== true;
      }
      const [fresh, directory] = await Promise.all([
        apiRef.current.project(project.project_id),
        apiRef.current.instances(project.project_id),
      ]);
      if (!activeRef.current || !fence.isCurrent(switchToken)) return null;
      if (modeUnavailable) {
        return {
          project: fresh,
          instances: directory.items,
          instanceId: enabledInstance.instance_id,
          label: enabledInstance.label,
          modeUnavailable: true,
          switchToken,
        };
      }
      const next = await apiRef.current.selectCoordinator(project.project_id, {
        command_id: ids.select,
        expected_version: fresh.version,
        instance_id: enabledInstance.instance_id,
        executor_ids: fresh.executor_ids,
        mode: desiredMode,
      });
      return {
        project: next,
        instances: directory.items,
        instanceId: enabledInstance.instance_id,
        label: enabledInstance.label,
        modeUnavailable: false,
        switchToken,
      };
    }, result => {
      if (!result || !activeRef.current || !fence.accept(result.switchToken)) return;
      lastInstancesFetchAtRef.current = Date.now();
      instancesLoadedRef.current = true;
      setInstances(current => mergeInstancesStable(current, result.instances));
      setInstancesLoaded(true);
      committed(result.project);
      if (result.modeUnavailable) {
        setStarting({ instanceId: result.instanceId });
        publishToast({
          id: 'ready-agent-fine-required',
          message: `${result.label} 当前配置未确认精细模式，请在开始对话中核对。`,
          tone: 'warning',
        });
        return;
      }
      publishToast({
        id: 'ready-agent-selected',
        message: `已切换为 ${result.label}`,
        tone: 'success',
      });
      window.requestAnimationFrame(() => composerInput.current?.focus({ preventScroll: true }));
    });
  }
  // A first message found no Agent it could start with: open the explicit choice, with the draft kept.
  const noAssistant = action === 'send' && command.error?.code === 'no_assistant';
  // The service names no member when a mention fails its team check; the draft's own picks show which ones no longer
  // resolve (outside this conversation's team, or renamed), so the user knows which @ to remove.
  const staleMentions = action === 'send' && (command.error?.code === 'member_not_in_team' || command.error?.code === 'member_renamed')
    ? activeMentions(draft, references.value.members ?? []).filter(item => !((!project.executor_ids.length || project.executor_ids.includes(item.instance_id)) && instances.some(instance => instance.instance_id === item.instance_id && instance.label === item.label)))
    : [];
  useEffect(() => { if (noAssistant) openConfiguration(() => setStarting({ createNew: true })); }, [noAssistant]);
  const queueCoordinator = useRef(coordinatorId);
  useEffect(() => { if (queueCoordinator.current !== coordinatorId) { queue.pause('主控已更换，核对待发送内容后继续队列。'); queueCoordinator.current = coordinatorId; } }, [coordinatorId]);
  // Only the current coordinator session's reading: after a restart or a new session the meter stays empty until that
  // session reports, rather than showing the old session's fill. Turns from older servers carry no session and still count.
  const coordinatorContext = useMemo(() => coordinatorId ? latestContext(feed.feed, turn => turn.role === 'coordinator' && turn.instance_id === coordinatorId && (!sessionId || turn.session_id === undefined || turn.session_id === sessionId)) : null, [feed.feed, coordinatorId, sessionId]);
  const coordinatorUsage = useMemo(() => {
    if (!coordinatorId) return null;
    const match = (turn: TurnView) =>
      turn.role === 'coordinator'
      && turn.instance_id === coordinatorId
      && (!sessionId || turn.session_id === undefined || turn.session_id === sessionId);
    const latest = latestTurn(feed.feed, match);
    if (!latest) return null;
    return latestTurn(feed.feed, turn => match(turn) && !!turn.usage && turn.session_id === latest.session_id)?.usage ?? null;
  }, [feed.feed, coordinatorId, sessionId]);
  const activeFilePaths = useMemo<ReadonlyMap<string, 'read' | 'write'>>(() => {
    const map = new Map<string, 'read' | 'write'>();
    const workspaceRoot = project.workspace;
    for (const activity of Object.values(feed.feed.activities)) {
      const turn = feed.feed.turns[activity.turn_id];
      if (turn && !ACTIVE_TURN_STATES.has(turn.state)) continue;
      collectActivityFilePaths(activity, workspaceRoot, map);
    }
    for (const run of Object.values(feed.feed.runs)) {
      if (!run.latest_activity) continue;
      if (run.turn_state && !ACTIVE_TURN_STATES.has(run.turn_state)) continue;
      collectActivityFilePaths(run.latest_activity, workspaceRoot, map);
    }
    return map;
  }, [feed.feed.activities, feed.feed.turns, feed.feed.runs, project.workspace]);
  const coordinatorFault = coordinatorFaultState(project);
  const coordinatorContinuing = !coordinatorFault && (!!project.coordinator_retry || !!project.coordinator_native_retry);
  const coordinatorStopping = project.coordinator_process?.state === 'stopping';
  // The animation follows the live process, not a retained retry or a queued input. Older services use the turn fact.
  const coordinatorRunning = project.coordinator_process ? project.coordinator_process.state === 'running' : coordinatorTurn?.state === 'running';
  const running = coordinatorRunning || coordinatorContinuing || coordinatorStopping;
  const coordinatorStopStatus = coordinatorStopping ? 'stopping' : controlAction === 'stop' && controlCommand.uncertain ? 'uncertain' : controlAction === 'stop' && controlCommand.busy ? 'submitting' : undefined;
  const queueContextReady = queueDraftReady && connected && visible && active && !interactionLocked && feed.loaded && !feed.error && !refreshError && project.status !== 'paused' && !project.handoff_pending && !project.recovery && !project.recovery_items.length && !project.pending_approvals.length && !project.pending_questions.some(item => !item.closed_reason && item.answer === null) && !project.reported_budget?.blockers.length && !turnsExhausted(project.authorization) && !coordinatorFault && project.available_actions.includes('send') && !controlCommand.locked;
  const queueReady = queueContextReady && !running;
  const queueCanResume = queueContextReady && !queueEdit && !command.locked && !command.conflict && !queueFlight.current;
  const continuingTurn = (coordinatorContinuing ? project.coordinator_retry?.failed_turn : null) ?? (coordinatorTurn && ['planned', 'writing', 'accepted', 'running'].includes(coordinatorTurn.state) ? coordinatorTurn.continuation_of : null);
  const interruptedTurn = interruptedQueueTurn(queue, coordinatorTurn, messages, feed.feed.turns, continuingTurn);
  // Temporary readiness gates do not turn an already queued instruction into another confirmation step.
  // A stop, an uncertain outcome or a changed coordinator still requires an explicit continuation.
  const queueHoldReason = !active ? serviceEnded ? '后台已结束；待发送草稿已保留。' : '后台正在退出；待发送草稿已保留。'
    : project.recovery || project.recovery_items.length || project.handoff_pending ? '会话需要恢复或核对；处理后请继续队列。'
    : coordinatorFault ? `${coordinatorFault.label}；处理后从主输入或现有恢复入口继续。`
    : interruptedTurn ? interruptedTurn.id === coordinatorTurn?.id ? '上一轮已停止或需要核对；处理后请继续队列。' : '队列等待期间有轮次失败或停止；核对后请继续队列。' : null;
  const queueHoldForTurn = active && !project.recovery && !project.recovery_items.length && !project.handoff_pending ? interruptedTurn?.id ?? (coordinatorFault ? project.coordinator_retry?.failed_turn : undefined) : undefined;
  const queueWaitingReason = !visible || interactionLocked ? '返回此对话后继续发送。'
    : !queueDraftReady ? '等待本机草稿恢复或冲突处理后继续发送。'
    : !connected ? '等待连接恢复后继续发送。'
    : !feed.loaded || feed.error || refreshError ? '等待对话记录恢复后继续发送。'
    : project.status === 'paused' ? '推进已暂停；恢复推进后继续发送。'
    : project.reported_budget?.blockers.length || turnsExhausted(project.authorization) ? `${reportedBudgetLabel(project.reported_budget) ?? '预算限制'}；处理后继续发送。`
    : project.pending_approvals.length || project.pending_questions.some(item => !item.closed_reason && item.answer === null) ? '等待问题或审批处理后继续发送。'
    : coordinatorFault ? `${coordinatorFault.label}；等待新的明确指令或恢复。`
    : coordinatorStopping ? '停止中，等待原生退出确认；待发送草稿已保留。'
    : coordinatorContinuing ? `${coordinatorStatus(project, messages, coordinatorTurn)}；本次自动继续结束后再发送。`
    : project.coordinator_queue_reason === 'startup_queue' ? 'Lab 正在依次启动原生会话；待发送草稿已保留。'
    : project.coordinator_queue_reason === 'coordinator_retry_backoff' ? '主控在退避等待，结束后继续原会话；待发送草稿已保留。'
    : project.coordinator_queue_reason === 'cost_reservation' ? '等待 Lab 结算在途费用，出现预算余量后继续队列。'
    : project.coordinator_queue_reason ? `${coordinatorStatus(project, messages, coordinatorTurn)}；出现空位后继续。` : null;
  useEffect(() => { if (queueHoldReason) queue.pause(queueHoldReason, queueHoldForTurn); }, [queueHoldReason, queueHoldForTurn, queue.items.length]);
  useEffect(() => {
    if (!queue.holdForTurn) return;
    const failed = feed.feed.turns[queue.holdForTurn]; const completed = completedAutoContinuation(failed, feed.feed.turns);
    if (failed && completed) queue.resumeAfterAutoContinuation(failed, completed);
  }, [queue.holdForTurn, feed.feed.turns]);
  function resumeQueue() {
    if (!queueCanResume) return;
    // Keep the acknowledged boundary with this queue across navigation; an ongoing turn's future failure is new.
    queue.resume(interruptedTurn ?? (coordinatorTurn?.state === 'completed' ? coordinatorTurn : null)); command.clear();
    if (queueReady && queue.items.length) sendQueued(queue.items[0], true);
  }
  useEffect(() => {
    if (action === 'send' && queueSending && command.error) { queue.pause('提交尚未完成；请先核对或重试原请求。'); if (!command.uncertain) { queue.rejected(queueSending); queueFlight.current = false; setQueueSending(null); } }
  }, [command.error, command.uncertain, queueSending, action]);
  useEffect(() => {
    if (!queueDraftReady || command.locked || !feed.loaded) return;
    const accepted = queue.items.find(item => item.request && messages.some(message => message.id === item.request!.command_id && message.author === 'user'));
    if (accepted?.request) queue.submitted(accepted.id, accepted.request.command_id);
  }, [queueDraftReady, command.locked, feed.loaded, messages, queue.items]);
  useEffect(() => {
    if (!queueHoldReason && !queueEdit && !command.locked && !command.conflict && !command.error && canReleaseDraft(queue, coordinatorTurn, messages, queueReady, feed.feed.turns)) sendQueued(queue.items[0]);
  }, [queue.items, queue.hold, queue.waitingFor, queueReady, queueHoldReason, queueEdit, coordinatorTurn, feed.feed.turns, messages, command.locked, command.conflict, command.error]);
  const coordinatorState = command.uncertain && action === 'send' ? '发送结果未确认' : command.busy && action === 'send' ? '正在发送…' : coordinatorStatus(project, messages, coordinatorTurn);
  const reports = project.summary_reports ?? NO_REPORTS;
  const transcriptEntries = useMemo(() => buildTranscript(scopeFeed(feed.feed, 'main'), reports), [feed.feed, reports]);
  const inspectableTurns = useMemo(
    () => transcriptEntries
      .filter((entry): entry is Extract<typeof entry, { kind: 'turn' }> => entry.kind === 'turn' && !entry.turn.summary_only && !entry.report)
      .map(entry => entry.turn),
    [transcriptEntries],
  );
  const [inspectedTurnId, setInspectedTurnId] = useState<string | null>(null);
  useEffect(() => {
    setInspectedTurnId(null);
  }, [project.project_id, project.conversation_id]);
  const inspectTurnDetails = useCallback((turn: TurnView) => {
    setInspectedTurnId(current => (current === turn.id ? null : turn.id));
  }, []);
  const selectInspectedTurn = useCallback((turnId: string) => {
    setInspectedTurnId(turnId);
    const viewport = conversationScrollRef.current;
    if (!viewport) return;
    const target = [...viewport.querySelectorAll<HTMLElement>('[data-transcript-anchor]')]
      .find(node => node.dataset.transcriptAnchor === `turn:${turnId}`);
    if (!target) return;
    const viewportRect = viewport.getBoundingClientRect();
    const targetRect = target.getBoundingClientRect();
    if (targetRect.top < viewportRect.top + 12 || targetRect.top > viewportRect.bottom - 60) {
      const maxScroll = Math.max(0, viewport.scrollHeight - viewport.clientHeight);
      const nextTop = Math.max(0, Math.min(maxScroll, viewport.scrollTop + targetRect.top - viewportRect.top - 24));
      if (typeof viewport.scrollTo === 'function') {
        viewport.scrollTo({ top: nextTop, behavior: motionReduced() ? 'auto' : 'smooth' });
      } else {
        viewport.scrollTop = nextTop;
      }
    }
  }, []);
  const inspectedTurnIndex = inspectedTurnId ? inspectableTurns.findIndex(item => item.id === inspectedTurnId) : -1;
  const inspectedTurn = inspectedTurnIndex >= 0
    ? inspectableTurns[inspectedTurnIndex]
    : (inspectedTurnId ? feed.feed.turns[inspectedTurnId] ?? null : null);
  const transcriptEmpty = transcriptEntries.length === 0;
  // Older history still to load means the project is not new, so the welcome is not shown.
  const conversationEmpty = transcriptEmpty && !feed.feed.history;
  const conversationTitle = project.conversation_name ?? (initializing ? '正在载入项目…' : coordinator?.label ?? '新对话');
  function exportMarkdown() {
    if (transcriptEmpty) {
      publishToast({ id: 'chat-export-empty', message: '当前对话暂无可导出的消息。', tone: 'info' });
      return;
    }
    try {
      exportConversationMarkdown({ title: conversationTitle, projectName: project.name, turns: transcriptEntries, workers, instances });
    } catch (error) {
      publishToast({ id: 'chat-export-error', message: `导出失败：${asApiError(error).message}`, tone: 'error' });
    }
  }
  function exportJson() {
    if (transcriptEmpty) {
      publishToast({ id: 'chat-export-empty', message: '当前对话暂无可导出的消息。', tone: 'info' });
      return;
    }
    try {
      exportConversationJson({ title: conversationTitle, projectName: project.name, turns: transcriptEntries, workers, instances });
    } catch (error) {
      publishToast({ id: 'chat-export-error', message: `导出失败：${asApiError(error).message}`, tone: 'error' });
    }
  }
  function runSlashCommand(id: SlashQuickCommandId) {
    if (id === 'btw') {
      if (!interactionLocked) {
        setBtwOpen(true);
        window.requestAnimationFrame(() => {
          const btwInput = composerInput.current?.closest('.chat-dock')?.querySelector<HTMLTextAreaElement>('.btw-side-question-input');
          if (btwInput && !btwInput.disabled) btwInput.focus({ preventScroll: true });
        });
      }
    } else if (id === 'new') {
      if (onCreateConversation && connected && !interactionLocked && !command.locked && !controlCommand.locked && !contextLocked) {
        onCreateConversation();
      }
    } else if (id === 'model') {
      if (coordinatorId && connected && !command.locked && !contextLocked) {
        chooseModel(coordinatorId);
      }
    } else if (id === 'focus') {
      if (collaboration.open && !contextLocked) closeContextSidebar();
    } else if (id === 'tasks') {
      if (!contextLocked) { showWorkspace('tasks'); collaboration.reveal(); }
    } else if (id === 'files') {
      if (!contextLocked) { showWorkspace('files'); collaboration.reveal(); }
    } else if (id === 'team') {
      if (connected && !command.locked && !contextLocked) openConfiguration(() => openTeam());
    } else if (id === 'export') {
      exportMarkdown();
    } else if (id === 'clear') {
      onDraft('');
    }
  }
  // History pages never change `rev`, so prepending older records neither follows the bottom nor flags news.
  const reportsSignature = useMemo(() => {
    if (!reports.length) return '';
    return reports.map(report => {
      const decisions = report.decisions.map(item => `${item.id}:${item.state}:${item.detail.length}`).join(',');
      return `${report.turn_id}:${report.sequence}:${report.status}:${report.summary.length}:${report.detail?.length ?? 0}:${decisions}`;
    }).join('|');
  }, [reports]);
  const conversationChange = `${feed.feed.rev ?? ''}|${reportsSignature}`;
  const reportQuestions = useMemo(() => [...project.question_history, ...project.pending_questions], [project.question_history, project.pending_questions]);
  // Stable transcript callbacks keep memoized turns memoized; each call still uses the latest state and guards.
  function openOutputs(target: RunOutputsTarget) { if (!interactionLocked && !contextLocked) { setRunOutputs(target); openInspector('outputs'); } }
  function forkFromMessage(item: { messageId: string; excerpt: string }) {
    if (!onForkConversation || !connected || interactionLocked || command.locked || controlCommand.locked || contextLocked) return;
    onForkConversation({
      sourceMessageId: sanitizeForkSourceMessageId(item.messageId),
      sourceLabel: formatForkSourceLabel(item.excerpt),
      excerpt: item.excerpt,
    });
  }
  const handlers = useLatest({ openQuestion, openTaskRecord, openRun, openApproval, openTask, insertMessageDraft, openWorkspaceFile, openMaterialComment, retryTurn, queueCurrentNext, forkFromMessage, openOutputs: (taskId: string, runId: string) => openOutputs({ taskId, runId, label: workers.find(item => item.task_id === taskId && item.run_id === runId)?.goal }) });
  const transcriptCallbacks = useMemo(() => ({
    onOpenTask: (taskId: string, runId?: string | null) => handlers.current.openTaskRecord(taskId, runId),
    onOpenRun: (taskId: string, runId: string) => handlers.current.openRun(taskId, runId),
    onOpenOutputs: (taskId: string, runId: string) => handlers.current.openOutputs(taskId, runId),
    onOpenApproval: (id: string) => handlers.current.openApproval(id),
    onOpenQuestion: (id: string) => handlers.current.openQuestion(id),
    onTaskManagement: (taskId?: string) => handlers.current.openTask(taskId),
    onQuote: (text: string) => handlers.current.insertMessageDraft(text, true),
    onReuse: (text: string) => handlers.current.insertMessageDraft(text, false),
    onOpenFile: (target: WorkspaceFileTarget) => handlers.current.openWorkspaceFile(target),
    onOpenMaterialComment: (target: MaterialRef, threadId: string) => handlers.current.openMaterialComment(target, threadId),
    onRetryTurn: (turnId: string) => handlers.current.retryTurn(turnId),
    onQueueCurrentNext: (messageId: string) => handlers.current.queueCurrentNext(messageId),
    onForkMessage: (item: { messageId: string; excerpt: string }) => handlers.current.forkFromMessage(item),
  }), [handlers]);
  // The coordinator's own restart prompt; executor Runs only get an informational note in their detail.
  const coordinatorRestart = project.instance_restarts?.find(item => item.instance_id === coordinatorId && (item.pending?.restartable || item.request));
  const coordinatorPending = coordinatorRestart?.pending ?? null;
  const pendingModel = Boolean(
    coordinatorPending && (
      coordinatorPending.native_config === true
      || coordinatorPending.categories.length === 0
      || coordinatorPending.categories.some(cat =>
        cat === 'model'
        || cat === 'provider'
        || cat === 'base_url'
        || cat === 'auth'
        || cat === 'profile'
        || cat === 'source'
        || !['reasoning_effort', 'service_tier', 'fast_mode', 'ultracode'].includes(cat),
      )
    ),
  );
  const pendingEffort = Boolean(
    coordinatorPending && coordinatorPending.categories.some(cat =>
      cat === 'reasoning_effort' || cat === 'service_tier' || cat === 'fast_mode' || cat === 'ultracode',
    ),
  );
  const restartOutcome = useRestartOutcome(project, coordinatorId);
  const paused = project.status === 'paused'; const reportsDisabled = interactionLocked || command.locked || controlCommand.locked;
  const pausedQueuedMessages = useMemo(() => {
    if (!paused) return [];
    return messages.filter(
      msg =>
        msg.delivery_applicable
        && !msg.retirement
        && msg.delivery === 'queued'
        && msg.effective_pending !== false,
    );
  }, [paused, messages]);
  const pausedQueuedCount = pausedQueuedMessages.length;
  const renderSummary = useCallback((report: SummaryReport) => <SummaryReportView report={report} instances={instances} workers={workers} questions={reportQuestions} paused={paused} disabled={reportsDisabled} onOpenQuestion={transcriptCallbacks.onOpenQuestion} onOpenTask={transcriptCallbacks.onTaskManagement}/>, [instances, workers, reportQuestions, paused, reportsDisabled, transcriptCallbacks]);
  const loaders = useMemo(() => ({ activity: feed.loadActivity, detail: feed.loadDetail }), [feed.loadActivity, feed.loadDetail]);
  const questionRecord = question ? project.question_history.find(item => item.id === question.id) : undefined;
  // Keep the placement chosen when opened, including if another answer or stop closes the question meanwhile.
  const questionInline = !!question && inlineQuestion;
  const questionSupportsAttachments = !!question && (!(questionRecord ?? question).native || (questionRecord ?? question).native?.input.kind === 'input');
  const questionPanel = question && <QuestionDialog key={question.id} inline={questionInline} focusOnOpen={questionOrigin === 'manual'} focusRequest={questionFocusRequest} api={api} projectId={project.project_id} question={questionRecord ?? question} record={questionRecord} taskLabel={questionRecord?.task_id ? workers.find(item => item.task_id === questionRecord.task_id)?.current_goal : undefined} open={!questionRecord?.closed_reason && project.pending_questions.some(item => item.id === question.id && item.answer === null)} answer={answer} onAnswer={setAnswer} formState={questionDrafts[question.id]?.form} onFormState={setQuestionForm} instances={instances} command={command} connected={connected} draftReady={questionDraftReady} draftStatus={!questionInline && <DraftSyncNotice scope={conversationKey(project)} kinds={['questions']}/>} attachments={questionSupportsAttachments ? questionAttachments[question.id] : undefined} onAddAttachments={questionSupportsAttachments ? files => { void addQuestionAttachments(question.id, files); } : undefined} onRemoveAttachment={questionSupportsAttachments ? id => removeQuestionAttachment(question.id, id) : undefined} onSubmit={() => submitAnswer()} onCancel={() => submitAnswer(true)} onRetry={() => submitAnswer(false, true)} onClose={closeQuestion} onReview={refresh} onDiscardDraft={questionHasDraft ? () => { questionMemory.clear(question.id); clearQuestionAttachments(question.id); closeQuestion(); } : undefined}/>;
  const activityConnected = connectionReady && active && feed.loaded && !feed.error;
  const canObserveRun = useCallback((_run: RunActivity, card: WorkerCard | undefined) => activityConnected && !!card && canObserveWorker(project, card), [activityConnected, project]);
  function openMaterials(target?: MaterialRef) { if (interactionLocked) return; setMaterialTarget(target); setMaterialsOpen(true); }
  function pinMaterial(target: MaterialRef, focusReading = true) { if (interactionLocked || !onPinnedMaterial || contextLocked) return; setMaterialCommentFocus(null); setInspectorView(null); inspectorHistory.current = []; files.close(); onPinnedMaterial(target); setMaterialsOpen(false); setSideView('material'); collaboration.reveal(); if (focusReading) setMaterialFocusRequest(value => value + 1); }
  function openMaterialComment(target: MaterialRef, threadId: string) {
    if (interactionLocked || command.locked || controlCommand.locked || contextLocked || !onPinnedMaterial) return;
    rememberSidebarOpener(); pinMaterial(target);
    setMaterialCommentFocus({ material: target, threadId, request: ++materialCommentRequest.current });
  }
  function openMaterialComments() {
    if (interactionLocked || command.locked || controlCommand.locked || contextLocked) return;
    showWorkspace('materials'); setMaterialShelfView('comments'); collaboration.reveal();
  }
  function openWorkspaceFile(target: WorkspaceFileTarget) {
    if (interactionLocked || command.locked || controlCommand.locked || contextLocked) return;
    recordStoredRecentFile(project.project_id, target.path, target.line ?? null);
    setInspectorView(null); inspectorHistory.current = []; files.open(target); setSideView('material'); collaboration.reveal(); setMaterialFocusRequest(value => value + 1);
  }
  const consumedSearch = useRef<number | null>(null);
  useEffect(() => {
    if (!searchNavigation || consumedSearch.current === searchNavigation.id || !visible || !connected || interactionLocked || command.locked || controlCommand.locked || contextLocked) return;
    const item = searchNavigation.item;
    if (item.kind === 'message') return;
    consumedSearch.current = searchNavigation.id;
    if (item.kind === 'file' && item.path) openWorkspaceFile({ path: item.path, ...(item.line !== null && item.line !== undefined ? { line: item.line } : {}) });
    else if (item.kind === 'material' && item.material) pinMaterial(item.material);
    else if (item.kind === 'task') openTask(item.task_id ?? item.id, item.run_id);
  }, [searchNavigation, visible, connected, interactionLocked, command.locked, controlCommand.locked, contextLocked]);
  function quoteWorkspaceFile(text: string): string | void {
    if (queueEdit) return '正在编辑待发送草稿，请先保存或取消编辑后再加入主草稿。';
    if (!visible || messageDraftLocked) return '当前草稿暂不可编辑，请先处理正在提交的内容。';
    const next = appendMessageDraft(mainDraft, text, false); if ('error' in next) return next.error;
    draftTouchedRef.current = true;
    liveMainDraftRef.current = next.text;
    onMainDraft(next.text);
    setLocalDraftFocusRequest(value => value + 1);
    collaboration.closeOverlay();
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        const input = composerInput.current;
        if (input && !input.disabled && !input.closest('[hidden], [inert]') && input.value === next.text) {
          input.focus({ preventScroll: true });
          input.setSelectionRange(next.text.length, next.text.length);
          input.scrollTop = input.scrollHeight;
        }
      });
    });
  }
  function referenceWorkspaceFile(target: WorkspaceFileTarget): string | void {
    if (queueEdit) return '正在编辑待发送草稿，请先保存或取消编辑后再引用文件。';
    if (!visible || messageDraftLocked) return '当前草稿暂不可编辑，请先处理正在提交的内容。';
    if (!mainReferences.addFile({ path: target.path, ...(target.line ? { line: target.line } : {}), ...(target.endLine ? { end_line: target.endLine } : {}) })) return '每条消息最多引用 16 个文件，请先移除一项再添加。';
    setLocalDraftFocusRequest(value => value + 1);
    collaboration.closeOverlay();
    window.requestAnimationFrame(() => {
      window.requestAnimationFrame(() => {
        const input = composerInput.current;
        if (input && !input.disabled && !input.closest('[hidden], [inert]')) input.focus({ preventScroll: true });
      });
    });
  }
  function showCollaborationWork(card?: WorkerCard) {
    if (card) openWorker(card); else { setTaskFilter('current'); setCurrentWorkRequest(value => value + 1); showWorkspace('tasks'); collaboration.reveal(); }
  }
  const pendingCount = projectAttentionCount(project, workers);
  const pendingLabel = pendingCount ? `待处理 ${pendingCount}` : undefined;
  function showPending(focus = true) {
    if (pendingCount === 0) setTaskFilter('attention');
    setAttentionViewRequest(value => value + 1);
    attentionFocusPending.current = focus;
    showWorkspace('tasks'); collaboration.reveal();
    if (!focus) return;
    window.requestAnimationFrame(() => {
      if (!attentionFocusPending.current) return;
      attentionFocusPending.current = false;
      const workspace = composerInput.current?.closest('.chat-workspace');
      const content = workspace?.querySelector<HTMLElement>('.collaboration-content'); if (content) content.scrollTop = 0;
      const heading = workspace?.querySelector<HTMLElement>('[data-attention-heading]');
      if (!heading?.closest('[hidden], [inert]') && !document.querySelector('[role="dialog"][aria-modal="true"]')) heading?.focus({ preventScroll: true });
    });
  }
  useEffect(() => {
    if (!attentionRequest || consumedAttention.current === attentionRequest.id || !active || !visible || !connected || interactionLocked || command.locked || controlCommand.locked) return;
    consumedAttention.current = attentionRequest.id;
    if (attentionRequest.kind === 'questions') {
      const pendingQuestion = project.pending_questions.find(item => item.answer === null && !item.closed_reason);
      if (pendingQuestion) { openQuestion(pendingQuestion.id); return; }
    } else if (attentionRequest.kind === 'approvals' && project.pending_approvals[0]) {
      command.clear(); setApproval(project.pending_approvals[0]); return;
    } else if (attentionRequest.kind === 'recoveries') {
      const actionable = actionableRecoveryItems(project);
      if (actionable[0]) { setRecoveryItem(actionable[0]); return; }
      if (unlistedCoordinatorRecovery(project)) { command.clear(); setRecovery(true); return; }
      if (project.handoff_pending && project.handoff_recovery != null) { setHandoffRecovery(true); return; }
    }
    showPending();
  }, [attentionRequest, active, visible, connected, interactionLocked, command.locked, controlCommand.locked, project]);

  const filesVisible = visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'files';
  const gitVisible = visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'git';
  const diagramsVisible = visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'diagrams';
  const browserVisible = visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'browser';
  useEffect(() => { if (filesVisible || fileSearchRequest > 0) setFilesVisited(true); }, [filesVisible, fileSearchRequest]);
  useEffect(() => { if (gitVisible) setGitVisited(true); }, [gitVisible]);
  useEffect(() => { if (diagramsVisible) setDiagramsVisited(true); }, [diagramsVisible]);
  useEffect(() => { if (browserVisible) setBrowserVisited(true); }, [browserVisible]);

  const hasProjectWideNotices = Boolean(project.default_conversation_id);
  useEffect(() => {
    if (!visible) return;
    const budgetTokens = Number(project.reported_budget?.reported_tokens ?? 0);
    const totalTokens = Number.isFinite(budgetTokens) && budgetTokens > 0
      ? budgetTokens
      : (coordinatorContext?.used_tokens ?? 0);
    const budgetCost = Number(project.reported_budget?.reported_cost_usd ?? 0);
    const reportedCostUsd = Number.isFinite(budgetCost) && budgetCost > 0 ? budgetCost : 0;
    if (hasProjectWideNotices) {
      publishStatusBarMetrics({ totalTokens, reportedCostUsd });
      return;
    }
    const activeWorkers = workers.filter(card => card.turn_state === 'running' || (card.status === 'running' && card.started && !card.exit)).length;
    const activeAgentsCount = (coordinatorRunning ? 1 : 0) + activeWorkers;
    const failureCount = (coordinatorFault ? 1 : 0) + workers.filter(card => card.exit === 'failed' || card.stage?.stage === 'failed').length;
    const urgent = Boolean(project.pending_approvals.length || project.recovery || project.recovery_items.length || project.handoff_pending || failureCount > 0);
    const attentionUrgent = pendingCount > 0 && urgent;
    if (typeof document !== 'undefined') {
      document.documentElement.dataset.attentionCount = String(pendingCount);
      document.documentElement.dataset.attentionUrgent = attentionUrgent ? '1' : '0';
      document.documentElement.dataset.activeAgents = String(activeAgentsCount);
      document.documentElement.dataset.attentionFailures = String(failureCount);
    }
    syncDesktopShellMetrics({
      activeAgents: activeAgentsCount,
      attentionCount: pendingCount,
      attentionUrgent,
      attentionFailures: failureCount,
    });
    publishStatusBarMetrics({
      activeAgents: activeAgentsCount,
      pendingCount,
      attentionFailures: failureCount,
      totalTokens,
      reportedCostUsd,
    });
  }, [
    visible,
    hasProjectWideNotices,
    workers,
    coordinatorRunning,
    coordinatorFault,
    pendingCount,
    project.pending_approvals.length,
    project.recovery,
    project.recovery_items.length,
    project.handoff_pending,
    project.reported_budget?.reported_tokens,
    project.reported_budget?.reported_cost_usd,
    coordinatorContext?.used_tokens,
  ]);
  useEffect(() => () => {
    publishStatusBarMetrics({
      totalTokens: 0,
      reportedCostUsd: 0,
    });
  }, []);
  useEffect(() => {
    if (hasProjectWideNotices) return;
    return () => {
      if (typeof document !== 'undefined') {
        delete document.documentElement.dataset.attentionCount;
        delete document.documentElement.dataset.attentionUrgent;
        delete document.documentElement.dataset.activeAgents;
        delete document.documentElement.dataset.attentionFailures;
      }
      syncDesktopShellMetrics({
        activeAgents: 0,
        attentionCount: 0,
        attentionUrgent: false,
        attentionFailures: 0,
      });
      publishStatusBarMetrics({
        activeAgents: 0,
        pendingCount: 0,
        attentionFailures: 0,
      });
    };
  }, [hasProjectWideNotices]);

  function citeDiagramSelection(payload: DiagramReferencePayload) {
    const refErr = referenceWorkspaceFile({ path: payload.path });
    const quoteErr = quoteWorkspaceFile(payload.citationText);
    if (refErr || quoteErr) setAttachError(refErr || quoteErr || '');
  }
  async function registerDiagramMaterial(path: string) {
    if (!connected || !active) throw new ApiError('unavailable', '连接恢复后才能将图表登记为项目资料。', 409);
    const normalized = path.replace(/\\/g, '/');
    const baseName = normalized.slice(normalized.lastIndexOf('/') + 1) || normalized;
    const title = (baseName.replace(/\.drawio(?:\.xml)?$/i, '') || baseName).slice(0, 200);
    await apiRef.current.createMaterial(project.project_id, {
      command_id: newId('material'),
      material_id: newId('mat'),
      title,
      category: '结果',
      tags: ['diagram', 'drawio'],
      content: { kind: 'workspace_file', path },
      change_note: `登记图表文件 ${path}`,
      origin: null,
      inputs: [],
    });
    publishToast({ id: 'diagram-material-registered', message: `已将「${title}」登记为项目资料`, tone: 'success' });
  }
  function attachBrowserScreenshot(att: BrowserAttachment) {
    const err = referenceWorkspaceFile({ path: att.path });
    if (err) {
      setAttachError(err);
      publishToast({ id: 'browser-attach-error', message: err, tone: 'error' });
      return;
    }
    const pathKey = att.path.replace(/\\/g, '/');
    const mime = 'image/png';
    setAttachmentMeta(current => ({
      ...current,
      [pathKey]: { ...current[pathKey], bytes: att.bytes, mime },
    }));
    if (connected && isImageAttachment(att.path, mime)) {
      void apiRef.current.workspaceFile(project.project_id, att.path).then(snap => {
        const previewUrl = URL.createObjectURL(snap.blob);
        if (!attachmentMountedRef.current || !activeAttachmentPathsRef.current.has(pathKey)) {
          URL.revokeObjectURL(previewUrl);
          return;
        }
        setAttachmentMeta(current => {
          const previousUrl = current[pathKey]?.previewUrl;
          if (previousUrl && previousUrl !== previewUrl) URL.revokeObjectURL(previousUrl);
          return {
            ...current,
            [pathKey]: { bytes: att.bytes ?? snap.blob.size, mime: snap.media_type || mime, previewUrl },
          };
        });
      }).catch(() => undefined);
    }
    publishToast({ id: 'browser-screenshot-attached', message: '已将浏览器截图加入对话附件', tone: 'success' });
  }
  function citeBrowserToChat(text: string, paths: string[]) {
    let error: string | undefined;
    for (const path of paths) {
      const refErr = referenceWorkspaceFile({ path });
      if (refErr && !error) error = refErr;
    }
    if (text.trim()) {
      const quoteErr = quoteWorkspaceFile(text);
      if (quoteErr && !error) error = quoteErr;
    }
    if (error) {
      setAttachError(error);
      publishToast({ id: 'browser-cite-error', message: error, tone: 'error' });
    } else {
      publishToast({ id: 'browser-cited', message: '已将浏览器内容引用到输入框', tone: 'success' });
    }
  }
  function sendBrowserErrorToChat(text: string) {
    const err = quoteWorkspaceFile(text);
    if (err) {
      setAttachError(err);
      publishToast({ id: 'browser-error-failed', message: err, tone: 'error' });
    } else {
      publishToast({ id: 'browser-error-sent', message: '已将控制台报错填入输入框', tone: 'info' });
    }
  }

  const stoppable = project.available_actions.includes('stop') || project.stoppable_scopes.length > 0;
  // Running is the normal state, so pause and project-level stop remain in the conversation menu while
  // the composer's bottom-right circular Stop button handles active coordinator or worker execution.
  const resumable = project.available_actions.includes('resume');
  const hasCoordinatorInlineStop = project.stoppable_scopes.some(scope => scope.kind === 'coordinator') || !!coordinatorStopStatus;
  const hasWorkerLiveExecution = project.stoppable_scopes.some(scope => scope.kind === 'run');
  const hasLiveExecution = running || hasCoordinatorInlineStop || hasWorkerLiveExecution;
  const showResumeAction = !paused && resumable;
  const showStopAction = false;
  const showExecutionControls = showResumeAction || showStopAction;
  const stopProject = () => {
    if (controlCommand.locked) return;
    controlCommand.clear();
    if (!hasLiveExecution) {
      control('stop', { kind: 'project' });
      return;
    }
    setConfirmProjectStop(true);
  };
  const controlDisabled = !connected || controlCommand.locked || controlCommand.conflict;
  const pauseControl = project.available_actions.includes('pause') && <button type="button" onClick={() => control('pause')} disabled={controlDisabled}><Pause size={14} strokeWidth={1.75}/>{project.conversation_id ? '暂停此对话' : '暂停项目推进'}</button>;
  const stopControl = stoppable && <button type="button" className="menu-danger" onClick={stopProject} disabled={controlDisabled}><Square size={14} strokeWidth={1.75}/>{project.conversation_id ? '停止此对话' : '停止整个项目'}</button>;
  const executionControls = (showExecutionControls || controlCommand.error) && <div className="conversation-controls" aria-label="对话执行控制">
    {showExecutionControls && <div className="conversation-control-actions">
      {showResumeAction && <Button size="sm" variant="secondary" className="conversation-resume rounded-full" icon={<Play size={14} strokeWidth={1.75}/>} onClick={() => control('resume')} disabled={!connected || project.handoff_pending || controlCommand.locked || controlCommand.conflict} title={project.handoff_pending ? '主控交接未完成，请先恢复交接' : undefined}>继续对话</Button>}
      {showStopAction && <Button size="sm" variant="danger-quiet" onClick={stopProject} disabled={!connected || controlCommand.locked || controlCommand.conflict}>{project.conversation_id ? '停止此对话' : '停止整个项目'}</Button>}
    </div>}
    {!confirmProjectStop && <CommandNotice command={controlCommand} onReview={refresh} connected={connected}/>}
  </div>;
  function handlePaneShortcut(target: PaneShortcutTarget) {
    if (inspectorView !== null) {
      setInspectorView(null);
      inspectorHistory.current = [];
    }
    if (target === 'summary') {
      if (!contextRailOpen) {
        setContextRailOpen(true);
        try {
          window.localStorage.setItem('prismlab:context-rail-open', 'true');
        } catch {
          // Ignore storage restriction
        }
      }
      collaboration.close();
      window.requestAnimationFrame(() => {
        const card = document.querySelector<HTMLElement>('[data-context-rail-card]');
        if (card) {
          if (!card.hasAttribute('tabindex')) card.tabIndex = -1;
          card.focus({ preventScroll: true });
        }
      });
      return;
    }
    const viewMap: Record<Exclude<PaneShortcutTarget, 'summary'>, WorkspaceView> = {
      files: 'files',
      diff: 'git',
      timetravel: 'tasks',
      browser: 'browser',
    };
    showWorkspace(viewMap[target]);
    collaboration.reveal();
  }
  usePaneShortcuts({
    enabled: visible && active && !interactionLocked && !contextLocked && !otherDialogOpen && !questionNavigationLocked && !command.locked && !controlCommand.locked,
    onShortcut: handlePaneShortcut,
  });

  const openQuestionId = question ? question.id : null;
  const trayApprovals = useMemo(
    () => (!visible || otherDialogOpen || questionInline ? [] : project.pending_approvals.filter(item => !item.recorded_decision)),
    [visible, otherDialogOpen, questionInline, project.pending_approvals],
  );
  const trayQuestions = useMemo(
    () => (!visible || otherDialogOpen
      ? []
      : project.pending_questions.filter(item => item.answer === null && !item.closed_reason && item.id !== openQuestionId)),
    [visible, otherDialogOpen, project.pending_questions, openQuestionId],
  );
  const coordinatorLive = !coordinatorId ? false : project.coordinator_process ? !['needs_attention', 'stopping'].includes(project.coordinator_process.state) : true;

  const steeringTraceItems = useMemo<SteeringTraceItem[]>(() => {
    const items: SteeringTraceItem[] = [];
    const seenIds = new Set<string>();
    const activeTurnId = coordinatorTurn?.id ?? null;

    function resolveTargetLabel(msg: Message): string | undefined {
      if (msg.target_run) {
        const targetWorker = workers.find(item => item.run_id === msg.target_run);
        if (targetWorker?.label) return `@${targetWorker.label}`;
      }
      if (msg.member_refs?.length) {
        return msg.member_refs.map(ref => `@${ref.label}`).join(' ');
      }
      if (msg.recipient) {
        const targetInstance = instances.find(item => item.instance_id === msg.recipient);
        if (targetInstance?.label) return `@${targetInstance.label}`;
      }
      return undefined;
    }

    for (const msg of messages) {
      if (msg.author !== 'user') continue;
      const text = stripReferencedConversationsBlock(msg.display_text ?? msg.text);
      const hasAttachments = Boolean(
        msg.file_refs?.length || msg.evidence_refs?.length || msg.resource_refs?.length,
      );
      const targetLabel = resolveTargetLabel(msg);
      const currentDelivery = msg.current_delivery;
      if (currentDelivery) {
        if (currentDelivery.state === 'not_written' || currentDelivery.state === 'rejected' || currentDelivery.state === 'uncertain') {
          seenIds.add(msg.id);
          items.push({
            id: msg.id,
            text,
            hasAttachments,
            mode: 'steer_current_turn',
            state: 'failed_retained',
            reason: currentDelivery.reason ?? '当前轮插话未生效，已保留在队列中',
            targetLabel,
            cancellable: false,
          });
          continue;
        }
        if (currentDelivery.state === 'prepared' || currentDelivery.state === 'attempting' || currentDelivery.state === 'awaiting_write' || currentDelivery.state === 'written' || currentDelivery.state === 'accepted') {
          seenIds.add(msg.id);
          items.push({
            id: msg.id,
            text,
            hasAttachments,
            mode: 'steer_current_turn',
            state: 'queued',
            reason: currentDelivery.reason ?? undefined,
            targetLabel,
            cancellable: false,
          });
          continue;
        }
        if (currentDelivery.state === 'processed') {
          if (running && (!activeTurnId || currentDelivery.target.turn_id === activeTurnId)) {
            seenIds.add(msg.id);
            items.push({
              id: msg.id,
              text,
              hasAttachments,
              mode: 'steer_current_turn',
              state: 'delivered',
              targetLabel,
              cancellable: false,
            });
          }
          continue;
        }
        if (currentDelivery.state === 'next_turn' && !msg.retirement && (msg.delivery === 'queued' || msg.delivery === 'writing') && msg.effective_pending !== false) {
          seenIds.add(msg.id);
          items.push({
            id: msg.id,
            text,
            hasAttachments,
            mode: 'next_turn',
            state: 'queued',
            reason: currentDelivery.reason ?? (paused ? '对话已暂停，恢复后自动送达' : undefined),
            targetLabel,
            cancellable: false,
          });
        }
        continue;
      }
      if (msg.delivery_applicable && !msg.retirement && (msg.delivery === 'queued' || msg.delivery === 'writing') && msg.effective_pending !== false) {
        seenIds.add(msg.id);
        items.push({
          id: msg.id,
          text,
          hasAttachments,
          mode: 'next_turn',
          state: 'queued',
          reason: paused ? '对话已暂停，恢复后自动送达' : undefined,
          targetLabel,
          cancellable: false,
        });
      }
    }

    return items;
  }, [messages, workers, instances, coordinatorTurn?.id, running, paused]);

  const menuItems = <>
    <h3>当前对话</h3>
    {onForkConversation && <button type="button" onClick={() => onForkConversation()} disabled={!connected || interactionLocked || command.locked || controlCommand.locked || contextLocked}><GitBranch size={14} strokeWidth={1.75}/>创建分支</button>}
    <button type="button" aria-label={project.conversation_id ? '对话进展' : '项目进展'} onClick={() => openInspector('progress')} disabled={interactionLocked || command.locked || controlCommand.locked}><ChartNoAxesGantt size={14} strokeWidth={1.75}/>进展</button>
    <button type="button" onClick={() => openConfiguration(() => openTeam())} disabled={!connected || command.locked}><Users size={14} strokeWidth={1.75}/>团队与模式</button>
    <button type="button" onClick={() => openInspector('usage')} disabled={!connected || command.locked}><SlidersHorizontal size={14} strokeWidth={1.75}/>用量设置</button>
    {!!project.open_material_comments && <button type="button" onClick={openMaterialComments} disabled={interactionLocked || command.locked || controlCommand.locked || contextLocked}><MessageCircle size={14} strokeWidth={1.75}/>未解决讨论 · {project.open_material_comments}</button>}
    {project.conversation_id && <button type="button" aria-label="共享成果" onClick={() => openInspector('shared')} disabled={!connected || command.locked}><Library size={14} strokeWidth={1.75}/>共享成果</button>}
    {notify.supported && <button type="button" aria-pressed={notify.enabled} title={notify.refused ? '浏览器已禁止通知，请在网站设置中允许' : undefined} disabled={notify.refused && !notify.enabled} onClick={() => void notify.toggle()}>{notify.enabled ? <Bell size={14} strokeWidth={1.75}/> : <BellOff size={14} strokeWidth={1.75}/>}后台通知</button>}
    <h3>会话信息</h3>
    <SessionActionsMenu
      conversationId={project.conversation_id ?? 'default'}
      nativeSessionId={project.coordinator?.native_session_id ?? project.coordinator_process?.native_session_id ?? null}
      resumeCommand={project.coordinator?.resume_command ?? project.coordinator_process?.resume_command ?? null}
      runtimeLabel={coordinator ? instanceRuntimeLabel(coordinator) : null}
      onRegenerateTitle={project.conversation_id && connected ? regenerateConversationTitle : undefined}
      compact
    />
    <h3>导出对话</h3>
    <button type="button" onClick={exportMarkdown} disabled={transcriptEmpty}><Download size={14} strokeWidth={1.75}/>导出 Markdown</button>
    <button type="button" onClick={exportJson} disabled={transcriptEmpty}><FileJson size={14} strokeWidth={1.75}/>导出 JSON</button>
    {((!showExecutionControls && pauseControl) || (!showStopAction && stopControl)) && <><h3>执行控制</h3>{!showExecutionControls && pauseControl}{!showStopAction && stopControl}</>}
  </>;
  const turnInfoCard = inspectedTurn ? (
    <TurnInfoCard
      turn={inspectedTurn}
      instances={instances}
      turnIndex={inspectedTurnIndex >= 0 ? inspectedTurnIndex : undefined}
      totalTurns={inspectableTurns.length}
      onPrevTurn={inspectedTurnIndex > 0 ? () => selectInspectedTurn(inspectableTurns[inspectedTurnIndex - 1].id) : undefined}
      onNextTurn={inspectedTurnIndex >= 0 && inspectedTurnIndex < inspectableTurns.length - 1 ? () => selectInspectedTurn(inspectableTurns[inspectedTurnIndex + 1].id) : undefined}
      onClose={() => setInspectedTurnId(null)}
    />
  ) : null;
  const activeConversationId = project.conversation_id ?? project.default_conversation_id ?? 'default';
  const lineage = useMemo(
    () => buildConversationLineage(activeConversationId, conversationTitle, projectConversations ?? []),
    [activeConversationId, conversationTitle, projectConversations],
  );
  const forkActionDisabled = !connected || interactionLocked || command.locked || controlCommand.locked || contextLocked;
  const lineageStrip = onSelectConversation ? (
    <LineageNavStrip
      className="chat-lineage-strip"
      current={lineage.current}
      ancestors={lineage.ancestors}
      childrenForks={lineage.childrenForks}
      onNavigate={conversationId => {
        if (!interactionLocked && !command.locked && !controlCommand.locked && !contextLocked) {
          onSelectConversation(conversationId);
        }
      }}
    />
  ) : null;
  const conversationDirectory = useMemo(
    () => messages
      .filter(message => message.author === 'user' && message.kind === 'text')
      .map(message => ({
        key: `message:${message.id}`,
        label: stripReferencedConversationsBlock(message.display_text ?? message.text).replace(/\s+/g, ' ').slice(0, 90),
      })),
    [messages],
  );
  const conversationSearchable = useMemo(() => {
    const labelById = new Map(instances.map(item => [item.instance_id, item.label]));
    return messages
      .filter(message => message.kind === 'text')
      .map(message => {
        const clean = stripReferencedConversationsBlock(message.display_text ?? message.text);
        return {
          key: `message:${message.id}`,
          label: clean.slice(0, 90),
          text: clean,
          author: message.author === 'user' ? '你' : (message.instance_id ? labelById.get(message.instance_id) : undefined) ?? '主控',
          observedAt: message.observed_at_ms,
        };
      });
  }, [messages, instances]);
  const conversation = <>{lineageStrip}<ConversationViewport visible={visible} running={coordinatorRunning} changeKey={conversationChange} empty={conversationEmpty} historyReady={feed.loaded} memoryKey={conversationKey(project)} bookmarkScopeKey={bookmarkScope} bookmarkedIds={bookmarkedIds} onJumpToBookmark={jumpToBookmark} scrollRef={conversationScrollRef} scrollToBottomRequest={scrollToBottomNonce} overlay={turnInfoCard} locateRequest={bookmarkLocate ?? (searchNavigation?.item.kind === 'message' ? { id: searchNavigation.id, key: `message:${searchNavigation.item.id}`, label: searchNavigation.item.title } : undefined)} directory={conversationDirectory} searchable={conversationSearchable} earlier={{ cursor: feed.feed.history, loading: feed.loadingEarlier, disabled: !connected, error: feed.earlierError?.message, onLoad: feed.loadEarlier }}>
    {conversationEmpty ? !serviceEnded && (!project.coordinator || (!initializing && feed.loaded)) && <ConversationWelcome readyAgents={readyAgents} onSelectReadyAgent={selectReadyRuntime} onPrompt={text => { draftTouchedRef.current = true; onDraft(text); composerInput.current?.focus(); }}/>
      : <Transcript feed={feed.feed} scope="main" precomputedTranscript={transcriptEntries} instances={instances} workers={workers} reports={reports} questions={reportQuestions} questionHistory={project.question_history} describeWorker={workerState} canObserveRun={canObserveRun} renderSummary={renderSummary} loaders={loaders} loadWorkspaceImage={loadWorkspaceImage}
        onQueueCurrentNext={transcriptCallbacks.onQueueCurrentNext} currentNextDisabled={interactionLocked || command.locked || command.conflict || !connected}
        isBookmarked={bookmarks.isBookmarked} onToggleBookmark={bookmarks.toggle}
        onForkMessage={onForkConversation ? transcriptCallbacks.onForkMessage : undefined} forkDisabled={forkActionDisabled}
        inspectedTurnId={inspectedTurnId} onInspectTurnDetails={inspectTurnDetails}
        conversationLookup={conversationRefLookup}
        resolveConversationRef={onResolveConversationRef}
        onOpenConversationRef={onOpenConversationRef}
        currentProjectId={project.project_id}
        onOpenTask={transcriptCallbacks.onOpenTask} onOpenRun={transcriptCallbacks.onOpenRun} onOpenApproval={transcriptCallbacks.onOpenApproval} onOpenQuestion={transcriptCallbacks.onOpenQuestion} onOpenOutputs={transcriptCallbacks.onOpenOutputs} onQuote={transcriptCallbacks.onQuote} onReuse={transcriptCallbacks.onReuse} draftActionsDisabled={messageDraftLocked} onRetryTurn={transcriptCallbacks.onRetryTurn} retryDisabled={interactionLocked || command.locked || !connected || !project.available_actions.includes('send')} onOpenFile={transcriptCallbacks.onOpenFile} fileActionsDisabled={interactionLocked || command.locked || controlCommand.locked || contextLocked} onOpenMaterialComment={onPinnedMaterial ? transcriptCallbacks.onOpenMaterialComment : undefined}/>}
  </ConversationViewport></>;
  const composerSlashCommands: ComposerSlashCommands = {
    nativeCommands: project.coordinator_commands,
    runtimeLabel: coordinator?.label || coordinator?.runtime,
    resources: activeSlash?.items ?? null,
    status: activeSlash?.status ?? 'idle',
    onOpen: loadSlashResources,
    onRunCommand: runSlashCommand,
    onPickResource: (selection, range) => {
      const result = insertResource(selection, range);
      if (result?.error) setAttachError(result.error);
    },
    onBrowseLibrary: range => openResources(range),
    disabledCommands: {
      btw: interactionLocked || !sideQuestionSupported,
      new: !onCreateConversation || !connected || interactionLocked || command.locked || controlCommand.locked || contextLocked,
      model: !coordinatorId || !connected || command.locked || contextLocked,
      export: transcriptEmpty,
      team: !connected || command.locked || contextLocked,
    },
  };
  const coordinatorBusy = running || (!!coordinatorTurn && ACTIVE_TURN_STATES.has(coordinatorTurn.state));
  const draftIsBtw = sideQuestionSupported && !queueEdit && (parseBtwCommand(draft) !== null || isBareBtwCommand(draft));
  const hasComposerDraft = Boolean(
    draft.trim()
    || references.value.evidence.length > 0
    || references.value.resources.length > 0
    || references.value.files?.length,
  );
  const canResumeConversation = paused
    && !serviceEnded
    && connected
    && resumable
    && !project.handoff_pending
    && !controlCommand.locked
    && !controlCommand.conflict;
  const canResumeAndSend = canResumeConversation
    && !queueEdit
    && !draftIsBtw
    && !running
    && !interactionLocked
    && !command.locked
    && !command.conflict
    && !project.recovery
    && !readiness
    && (Boolean(project.coordinator) || (!initializing && canQuickStart(project)));
  const btwToggleControl = sideQuestionSupported ? (
    <button
      type="button"
      className="composer-tray-btn composer-btw-trigger"
      aria-label="旁路提问 (/btw)"
      aria-expanded={btwOpen}
      title={sideQuestionAvailable ? '旁路提问 (/btw)：只读、不调用工具、不写入主对话' : (sideQuestionDisabledReason ?? '旁路提问 (/btw)')}
      disabled={interactionLocked}
      onClick={() => setBtwOpen(open => !open)}
    >
      <MessageCircle size={13} strokeWidth={1.85} aria-hidden="true"/>
      <span>/btw</span>
      {askingBtwCount > 0 && <span className="composer-btw-count tabular-nums">{askingBtwCount}</span>}
    </button>
  ) : null;
  const composer = <>
    {questionInline && questionPanel}
    {!serviceEnded && !project.coordinator && !initializing && !canQuickStart(project) && <Button size="sm" disabled={!connected} onClick={() => onTaskManagement()}>直接安排任务</Button>}
    <DraftSyncNotice scope={conversationKey(project)} kinds={['composer', 'references', 'queue', 'questions']}/>
    <BtwSideQuestionCard
      key={activeConversationScope}
      open={btwOpen && sideQuestionSupported}
      supported={sideQuestionSupported}
      coordinatorBusy={coordinatorBusy}
      exchanges={btwExchanges}
      onAsk={askSideQuestion}
      onClear={clearBtwExchanges}
      onClose={() => setBtwOpen(false)}
      disabled={!connected || !sideQuestionAvailable}
      disabledReason={sideQuestionDisabledReason}
    />
    <div className="composer-dock-shell" onKeyDownCapture={handleComposerKeyDownCapture}>
      <div className="composer-dock-stack">
        <div className="composer-dock-stack-inner">
          <AgentRequestBubbleTray
            approvals={trayApprovals}
            questions={trayQuestions}
            instances={instances}
            workers={workers}
            questionHistory={project.question_history}
            coordinatorId={coordinatorId}
            coordinatorLive={coordinatorLive}
            disabled={!connected || interactionLocked || command.locked || controlCommand.locked}
            onApprove={item => decideInlineApproval(item, 'allow')}
            onDeny={item => decideInlineApproval(item, 'deny')}
            onOpenApprovalDetail={item => openApproval(item.id)}
            onAnswerQuestion={answerTrayQuestion}
            onOpenQuestionDetail={item => openQuestion(item.id)}
          />
          {project.pending_coordinator_wakeup && project.pending_coordinator_wakeup.items.length > 0 && !paused && (
            <CoordinatorWakeupCard
              api={api}
              project={project}
              pending={project.pending_coordinator_wakeup}
              instances={instances}
              connected={connected}
              disabled={interactionLocked || command.locked || controlCommand.locked}
              onUpdated={committed}
              onFailure={onFailure}
            />
          )}
          {configurationFlow && onResumeConfiguration && <div className="notice info configuration-continuation" role="status"><span>助手配置已保留，可返回继续。</span><Button size="sm" variant="quiet" onClick={onResumeConfiguration} disabled={!connected || command.locked || controlCommand.locked}>继续助手配置</Button></div>}
          <ChatNotices project={project} coordinator={coordinator} instances={instances} draftQuestionIds={draftQuestionIds} initializing={initializing} connected={connected} locked={command.locked} refreshError={refreshError} feedError={feed.visibleError?.message} refreshing={refreshingSnapshot} feedRefreshing={feed.refreshing || feed.retrying} onOpenQuestion={openQuestion} activeQuestionId={questionInline ? question?.id : undefined}
            onRetryRefresh={retryRefresh} onRetryFeed={handleRetryFeed} onStart={() => openConfiguration(() => setStarting({}))} onProfile={() => coordinator && openConfiguration(() => setNativeProfile(coordinator.instance_id))} onAuthorize={() => openInspector('usage')}/>
          <RuntimeActivityNotice state={coordinatorTurn?.state} lastActivityAt={coordinatorTurn?.last_activity_at_ms} enabled={activityConnected && canObserveCoordinator(project)}/>
          {coordinatorTurn?.state === 'interrupted' && !running && coordinatorTurnHasSignal && dismissedInterruptedTurnId !== coordinatorTurn.id && (
            <div className="composer-continuation" role="status">
              <span>{coordinatorTurnHasOutput ? '本轮已停止，已有输出保留' : '本轮已停止'}</span>
              <button type="button" className="composer-continuation-action" onClick={prepareContinuation} disabled={interactionLocked || command.locked}>
                {draft.trim() ? '编辑当前草稿' : '填写继续指令'}
              </button>
              <button
                type="button"
                className="composer-continuation-dismiss"
                aria-label="关闭本轮停止提示"
                title="关闭提示"
                onClick={() => setDismissedInterruptedTurnId(coordinatorTurn.id)}
              >
                <X size={13} strokeWidth={1.85} aria-hidden="true"/>
              </button>
            </div>
          )}
          {command.error && action !== 'send' && action !== 'answer' && <CommandNotice command={command} onReview={refresh} connected={connected}/>}
          {paused && !serviceEnded && (
            <Callout
              tone="warning"
              className="composer-paused-banner"
              label="对话已暂停"
              icon={<Pause size={14} strokeWidth={1.75} aria-hidden/>}
              actions={
                <>
                  <Button
                    size="sm"
                    variant={hasComposerDraft && canResumeAndSend ? 'secondary' : 'primary'}
                    icon={<Play size={14} strokeWidth={1.75} aria-hidden/>}
                    busy={controlAction === 'resume' && controlCommand.busy}
                    onClick={() => control('resume')}
                    disabled={!canResumeConversation || resumingAndSending}
                    title={project.handoff_pending ? '主控交接未完成，请先恢复交接' : undefined}
                  >
                    继续对话
                  </Button>
                  {hasComposerDraft && canResumeAndSend && (
                    <Button
                      size="sm"
                      variant="primary"
                      icon={<ArrowUp size={14} strokeWidth={1.75} aria-hidden/>}
                      busy={resumingAndSending && command.busy}
                      onClick={() => resumeAndSend()}
                      disabled={!canResumeAndSend}
                    >
                      继续并发送
                    </Button>
                  )}
                </>
              }
            >
              <span className="composer-paused-copy">
                <strong className="composer-paused-title">对话已暂停</strong>
                {pausedQueuedCount > 0 ? (
                  <>
                    <span className="composer-paused-count tabular-nums">{pausedQueuedCount} 条待投递</span>
                    <span className="composer-paused-reason">对话已暂停，恢复后自动送达</span>
                  </>
                ) : (
                  <span className="composer-paused-reason">
                    {hasComposerDraft && canResumeAndSend
                      ? '发送将自动恢复对话'
                      : '恢复后继续接收与投递'}
                  </span>
                )}
              </span>
            </Callout>
          )}
          {!project.recovery_items.some(item => item.role === 'coordinator') && <RecoveryNotice project={project} connected={connected} disabled={command.locked} api={api} onSaved={committed} onFailure={onFailure} onOpen={() => { command.clear(); setRecovery(true); }}/>}
          {coordinatorRestart && coordinator ? <RestartPrompt api={api} project={project} restart={coordinatorRestart} label={coordinator.label} connected={connected} onSaved={committed} onRefresh={refresh} onFailure={onFailure}/>
            : restartOutcome.outcome && coordinator && <RestartResult key={restartOutcome.outcome.key} label={coordinator.label} fresh={restartOutcome.outcome.fresh} onDismiss={restartOutcome.dismiss}/>}
          <SteeringTraceStrip
            items={steeringTraceItems}
            placement="composer"
            disabled={interactionLocked || command.locked}
            onCancelQueued={id => {
              if (!queueEdit && queueDraftReady && queue.items.some(draft => draft.id === id)) {
                queue.remove(id);
              }
            }}
            onMoveToNextTurn={id => {
              const target = messages.find(msg => msg.id === id);
              if (target?.current_delivery?.can_send_next) {
                queueCurrentNext(id);
              }
            }}
          />
          <ComposerQueue items={queue.items} hold={queueHoldReason ?? queue.hold} waitingReason={queueWaitingReason} disabled={interactionLocked || command.locked || !queueDraftReady} editing={queueEdit?.id} canRelease={queueReady} canSteerNow={Boolean(running && project.current_turn_target && queueContextReady && !queueEdit && !command.locked && !command.conflict)} canResume={queueCanResume} waitingForTurn={running} onEdit={editQueued} onRemove={queue.remove} onResume={resumeQueue} onPause={() => queue.pause('队列已暂停；已有草稿保留。')} onSend={item => sendQueued(item, true)} onSteerNow={steerQueued}/>
          {attachError && <Notice tone="error" compact role="alert">{attachError}</Notice>}
          {retryNotice && <Notice tone="warning" compact role="status">{retryNotice}</Notice>}
        </div>
      </div>
      <ChatComposer onAttachFiles={files => void attachFiles(files)} attaching={attaching} resourceMode={nativeMcp.onDemand ? 'on_demand' : undefined} value={draft} onChange={editDraft} onSend={send} onStop={() => { if (hasCoordinatorInlineStop && !hasWorkerLiveExecution) control('stop', { kind: 'coordinator' }); else stopProject(); }} stopLabel={hasWorkerLiveExecution ? (project.conversation_id ? '停止此对话' : '停止整个项目') : '停止项目助手本轮'} coordinatorLabel={coordinator?.label} initializing={initializing} canSend={!!queueEdit || (draftIsBtw && !interactionLocked) || (running && intent === 'queue' ? queueDraftReady && !interactionLocked && !command.locked : canResumeAndSend || (connected && (project.available_actions.includes('send') || (!project.coordinator && !initializing && canQuickStart(project))) && !command.conflict && !command.locked))} canStop={connected && hasLiveExecution && stoppable && !controlCommand.locked && !controlCommand.conflict} sending={command.busy && action === 'send' && !queueSending} stopStatus={coordinatorStopStatus} locked={composerLocked} disabledReason={running && intent === 'queue' && !queueDraftReady ? '正在恢复或核对本机草稿，处理完成后可发送。' : disabledReason} hideHelp={(running && intent === 'queue' && !queueDraftReady) || (paused && canResumeAndSend) || disabledReason === readiness?.reason || disabledReason === '主控会话待核对，请先查看恢复要求。'} error={action === 'send' ? (staleMentions.length ? `${command.error?.message ?? ''}失效的点名：${staleMentions.map(item => `@${item.label}`).join('、')}。` : command.error?.message) : undefined}
        mentions={{ members: mentionTeam.members, status: mentionTeam.status, onOpen: mentionTeam.load, onPick: pickMember }} onRetry={action === 'send' && command.uncertain && connected ? () => void command.retry() : undefined}
        fileMentions={{ items: fileMentions.items, status: fileMentions.status, error: fileMentions.error, truncated: fileMentions.truncated, onOpen: fileMentions.load, onPick: pickFile }}
        slashCommands={composerSlashCommands}
        renderToolbox={actions => <ComposerToolboxMenu
          disabled={actions.locked}
          attaching={actions.attaching}
          onAttachClick={actions.triggerAttach}
          mentions={{ members: mentionTeam.members, status: mentionTeam.status, onOpen: mentionTeam.load, onSelectMember: actions.insertMember }}
          fileMentions={{ items: fileMentions.items, status: fileMentions.status, error: fileMentions.error, truncated: fileMentions.truncated, onOpen: fileMentions.load, onSelectFile: file => { const err = referenceWorkspaceFile({ path: file.path, line: file.line, endLine: file.end_line }); if (err) setAttachError(err); } }}
          materials={toolboxMaterialsProp}
          slashCommands={composerSlashCommands}
          resourceMode={nativeMcp.onDemand ? 'on_demand' : undefined}
          onToggleResourceMode={connected ? nextOnDemand => {
            nativeMcp.choose(nextOnDemand);
            publishToast({
              id: 'native-mcp-mode',
              message: nextOnDemand
                ? '已切换为 MCP 按需加载（新会话生效）'
                : '已切换为加载本机全部 MCP（新会话生效）',
              tone: 'info',
              durationMs: 2400,
            });
          } : undefined}
          resourceModeBusy={nativeMcp.busy}
          builtinSkills={activeSlash?.builtinSkills}
          builtinMcps={activeSlash?.builtinMcps}
          localResources={activeSlash?.localResources}
          onPickBuiltinOrLocalResource={handlePickBuiltinOrLocalResource}
          onOpenResources={() => openResources()}
          onSelectSnippet={actions.insertSnippet}
          onOpenSnippetsManager={actions.openSnippetsManager}
          onOpenHistory={actions.openHistory}
          onManageTeam={() => openConfiguration(() => openTeam())}
        />}
        inputRef={composerInput} viewportRef={conversationScrollRef} running={hasLiveExecution} intent={running ? intent : 'supplement'} currentAvailable={!!project.current_turn_target} editing={queueEdit ? queue.items.findIndex(item => item.id === queueEdit.id) : undefined} onCancelEdit={cancelQueueEdit} onOpenResources={openResources}
        hasAttachments={!!references.value.evidence.length || !!references.value.resources.length || !!references.value.files?.length} attachments={<EvidenceDrafts value={enrichedReferences} disabled={interactionLocked || command.locked} onRemove={references.remove} onRemoveResource={references.removeResource} members={activeMentions(draft, references.value.members ?? [])} onRemoveMember={references.removeMember} onRemoveFile={references.removeFile} onOpenFile={openWorkspaceFile}/>}
        usage={coordinatorUsage}
        contextIndicator={coordinator ? <ComposerContextIndicator key={`${conversationKey(project)}:${sessionId ?? 'none'}`} context={coordinatorContext} usage={coordinatorUsage} sessionLabel={project.conversation_name || '当前对话'}/> : undefined}
        selectors={<ComposerSelectors instance={coordinator} defaultModel={coordinatorComposerDefaultModel} nativeThinking={nativeThinking} controls={coordinatorControls} context={coordinatorContext} usage={coordinatorUsage} hideInlineContext executorCount={project.executor_ids.length} readyRuntimes={readyRuntimes} onQuickAddRuntime={selectReadyRuntime} initializing={initializing || (Boolean(project.coordinator) && !coordinator && !instancesLoaded)} automatic={!project.coordinator && canQuickStart(project)} disabled={!connected || command.locked || controlCommand.locked} pendingModel={pendingModel} pendingEffort={pendingEffort} expanded={!!unifiedPicker} effortExpanded={!!effortPopover} effortUnsupported={coordinatorEffortAvailability?.kind === 'unsupported'} onUnified={(focus, anchorEl) => openConfiguration(() => { choiceAnchor.current = anchorEl; setEffortPopover(null); setUnifiedPicker({ focus, anchor: anchorEl }); })} onEffort={(anchorEl, modelAnchorEl) => openConfiguration(() => { choiceAnchor.current = anchorEl; setUnifiedPicker(null); setEffortPopover({ anchor: anchorEl, modelAnchor: modelAnchorEl ?? null }); })} onAgent={() => openConfiguration(() => { choiceAnchor.current = document.activeElement as HTMLElement | null; if (instances.length || readyRuntimes.some(item => item.installed)) setAgentPicker(true); else setStarting({ createNew: true }); })} onModel={() => coordinator && chooseModel(coordinator.instance_id)}/>}
        modeControl={<ComposerModePopover api={api} project={project} instances={instances} runtimeOptions={runtimeOptions} startMode={startMode} connected={connected} disabled={!connected || command.locked || controlCommand.locked || contextLocked} onUpdated={modeCommitted} onOpenTeamMode={() => openConfiguration(() => openTeam('mode'))} onQuickModeChange={canQuickStart(project) ? setQuickStartMode : undefined} onFailure={onFailure}/>}
        wakeupControl={(project.coordinator || canQuickStart(project)) ? <CoordinatorWakeupSwitch api={api} project={project} connected={connected} disabled={!connected || command.locked || controlCommand.locked || contextLocked} onUpdated={committed} onFailure={onFailure}/> : undefined}
        teamControl={btwToggleControl}
        conversationRefLookup={conversationRefLookup}
        onResolveConversationRef={onResolveConversationRef}
        onOpenConversationRef={onOpenConversationRef}
        availableConversations={availableConversations}
        currentProjectId={project.project_id}
        currentConversationId={activeConversationId}/>
    </div>
    {action === 'send' && command.conflict && <CommandNotice command={command} onReview={refresh} connected={connected}/>}
  </>;
  const panel = <CollaborationPanel project={project} instances={instances} workers={workers} runs={feed.feed.runs} initializing={initializing} connected={connected} activityConnected={activityConnected} locked={interactionLocked || command.locked} controlLocked={interactionLocked || controlCommand.locked} showRoster={false} showStop={false} attentionRequest={attentionViewRequest} currentWorkRequest={currentWorkRequest} embedded
    planContext={{ api, projectId: project.project_id, active: active && visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'tasks', selectedPlanId: focusedPlanId, onSelectPlan: setFocusedPlanId, onTask: openTask, onFailure }}
    onOpenQuestion={openQuestion} onOpenApproval={item => { command.clear(); setApproval(item); }} onOpenRecovery={setRecoveryItem} onOpenCoordinatorRecovery={() => { command.clear(); setRecovery(true); }} onOpenHandoffRecovery={() => setHandoffRecovery(true)} onOpenWorker={card => openWorker(card)}
    onTaskManagement={() => onTaskManagement()} onSetup={() => openConfiguration(() => openTeam())} onAuthorization={() => openInspector('usage')} onStopProject={stopProject} onOpenOutputs={transcriptCallbacks.onOpenOutputs} selectedFilter={taskFilter} onFilter={setTaskFilter}/>;

  const material = files.current ? <Suspense fallback={PANE_FALLBACK}><WorkspaceFileDock key={files.current.id} api={api} projectId={project.project_id} target={files.current.target} reading={files.current.reading} connected={connectionReady && active} visible={visible && collaboration.open && !inspectorView && sideView === 'material'} gitFileStatuses={gitFileStatuses} onQuote={quoteWorkspaceFile} onReferenceFile={path => { const err = referenceWorkspaceFile({ path }); if (err) setAttachError(err); }} quoteDisabled={messageDraftLocked} onFailure={onFailure} onOpenFile={openWorkspaceFile} onRegisterMaterial={registerDiagramMaterial} onBack={files.hasBack ? files.back : undefined} onClose={() => { files.close(); setSideView(pinnedMaterial ? 'material' : 'collaboration'); setMaterialFocusRequest(value => value + 1); }}/></Suspense>
    : pinnedMaterial && <Suspense fallback={PANE_FALLBACK}><MaterialDock api={api} projectId={project.project_id} target={pinnedMaterial} tabs={pinnedMaterials} readings={materialReadings} onSelect={target => pinMaterial(target, !document.activeElement?.closest('.material-dock-tabs'))} onCloseTab={onClosePinnedMaterial} instances={instances} workers={workers} connected={connectionReady && active} visible={visible && collaboration.open && !inspectorView && sideView === 'material'} reading={materialReading} focusThreadId={materialCommentFocus?.material.material_id === pinnedMaterial.material_id && materialCommentFocus.material.version === pinnedMaterial.version ? materialCommentFocus.threadId : null} focusThreadRequest={materialCommentFocus?.request} onFailure={onFailure} onLockedChange={pendingCallbacks.material} onOpenDetails={openMaterials} onOpenRun={openRun} onUnpin={() => { if (interactionLocked) return; setMaterialCommentFocus(null); onPinnedMaterial?.(null); setSideView('collaboration'); setMaterialFocusRequest(value => value + 1); }}/></Suspense>;
  const filesExplorer = (filesVisible || filesVisited) ? <Suspense fallback={PANE_FALLBACK}><WorkspaceFileExplorer
    api={api}
    projectId={project.project_id}
    activePath={files.current?.target.path ?? null}
    connected={connectionReady && active}
    visible={filesVisible}
    searchModeRequest={fileSearchRequest}
    activeFilePaths={activeFilePaths}
    gitFileStatuses={gitFileStatuses}
    onOpenFile={(path, line) => openWorkspaceFile({ path, ...(line ? { line } : {}) })}
    onQuoteFile={(path, line) => {
      const err = referenceWorkspaceFile({ path, ...(line ? { line } : {}) });
      if (err) setAttachError(err);
      else publishToast({ id: 'file-quoted', message: line ? `已引用文件 ${path}:${line}` : `已引用文件 ${path}`, tone: 'info' });
    }}
    onQuotePath={path => {
      const err = referenceWorkspaceFile({ path });
      if (err) setAttachError(err);
      else publishToast({ id: 'file-quoted', message: `已引用文件 ${path}`, tone: 'info' });
    }}
    onOpenDiagrams={() => { showWorkspace('diagrams'); collaboration.reveal(); }}
  /></Suspense> : <></>;
  const gitPanel = (gitVisible || gitVisited) ? <Suspense fallback={PANE_FALLBACK}><WorkspaceGitPanel
    api={api}
    projectId={project.project_id}
    conversationId={project.conversation_id ?? 'default'}
    connected={connectionReady && active}
    onOpenFile={path => openWorkspaceFile({ path })}
    onQuoteText={text => {
      const err = quoteWorkspaceFile(text);
      if (err) setAttachError(err);
    }}
    onClose={() => { if (!contextLocked) showWorkspace('tasks'); }}
  /></Suspense> : <></>;
  const diagramsPanel = (diagramsVisible || diagramsVisited) ? <Suspense fallback={PANE_FALLBACK}>{(
    activeDiagramPath ? <div className="ds-studio-pane">
      <div className="ds-studio-backbar">
        <button type="button" className="ds-studio-back-btn" onClick={() => { void (async () => { await diagramFlushRef.current?.(); setActiveDiagramPath(null); })(); }}>
          <ArrowLeft size={13} aria-hidden="true"/><span>全部图表</span>
        </button>
        <span className="ds-studio-back-path mono" title={activeDiagramPath}>{activeDiagramPath}</span>
      </div>
      <DiagramStudio
        key={activeDiagramPath}
        projectId={project.project_id}
        path={activeDiagramPath}
        client={diagramClient}
        visible={diagramsVisible}
        onFlushRef={diagramFlushRef}
        readOnly={!connected}
        onCiteSelection={citeDiagramSelection}
        onRegisterMaterial={registerDiagramMaterial}
      />
    </div> : <DiagramListPanel
      projectId={project.project_id}
      client={diagramClient}
      onOpenDiagram={path => setActiveDiagramPath(path)}
      onCountChange={setDiagramCount}
      onRenamedDiagram={(oldPath, newPath) => { if (activeDiagramPath === oldPath) setActiveDiagramPath(newPath); }}
      onDeletedDiagram={path => { if (activeDiagramPath === path) setActiveDiagramPath(null); }}
    />
  )}</Suspense> : <></>;
  const browserPanel = (browserVisible || browserVisited) ? <Suspense fallback={PANE_FALLBACK}><BrowserPanel
    projectId={project.project_id}
    conversationId={project.conversation_id}
    visible={browserVisible}
    token={api.token}
    transport={api.transport}
    onAttachToChat={attachBrowserScreenshot}
    onCiteToChat={citeBrowserToChat}
    onSendErrorToChat={sendBrowserErrorToChat}
    onActiveChange={setBrowserActive}
  /></Suspense> : <></>;
  const teamVisible = visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'team';
  const autoTeamActive = project.executor_ids.length === 0;
  const teamSetup = setup ? <AgentSetup embedded autoTeamActive={autoTeamActive} showScheduling active={teamVisible && configurationFlow !== 'team' && (manualTeam || project.executor_ids.length > 0)} sectionRequest={teamSection} onPendingChange={pendingCallbacks.team} onChooseModel={instance => { rememberInstance(instance); chooseModel(instance.instance_id); }} navigationError={configurationError} onManageChannels={onConfigureChannels ? instance => configureChannels('team', instance) : undefined} api={api} project={project} instances={instances} connected={connected} onClose={closeContextSidebar} onSaved={next => { committed(next); publishToast({ id: 'chat-configuration-saved', message: '团队已保存', tone: 'success' }); }} onProgress={update} onRefresh={refresh} onFailure={onFailure}/>
    : <Button size="sm" onClick={() => openTeam()} disabled={!connected}>选择执行者</Button>;
  const conversationTeamHeader = (
    <div className="team-panel-scope-row">
      <span className="team-panel-scope-badge" data-scope={teamScope}>
        {teamScope === 'custom' ? '本对话自定义' : '沿用全局'}
      </span>
      <Button
        size="sm"
        variant="quiet"
        className="team-panel-scope-trigger"
        icon={<SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden />}
        disabled={!connected || interactionLocked || command.locked}
        onClick={() => setConversationTeamOpen(true)}
      >
        本对话团队
      </Button>
    </div>
  );
  // An automatic team shows who can take work; choosing members, the mode or a new assistant by hand is one step below.
  const team = (
    <>
      {conversationTeamHeader}
      {project.executor_ids.length ? teamSetup : <><TeamAutomatic api={api} project={project} active={teamVisible} connected={connected} hideAdvanced/>
        <details className="team-manual" open={manualTeam} onToggle={event => setManualTeam(event.currentTarget.open)}><summary>手动指定主控、成员与运行模式</summary>{teamSetup}</details></>}
    </>
  );
  const shelfActive = visible && collaboration.open && !inspectorView && sideView === 'collaboration' && workspaceView === 'materials';
  const shelf = materialShelfView === 'comments' ? <MaterialCommentInbox api={api} projectId={project.project_id} instances={instances} connected={connectionReady && active} active={shelfActive} expectedCount={project.open_material_comments ?? 0} disabled={interactionLocked || command.locked || controlCommand.locked || contextLocked} onBack={() => { if (!contextLocked) setMaterialShelfView('materials'); }} onOpen={openMaterialComment} onFailure={onFailure}/>
    : <>{!!project.open_material_comments && <button type="button" className="material-shelf-comment-entry" disabled={interactionLocked || command.locked || controlCommand.locked || contextLocked} onClick={() => setMaterialShelfView('comments')}><MessageCircle size={15}/><span>{project.open_material_comments} 条未解决讨论</span><ChevronRight size={15}/></button>}<MaterialShelf api={api} projectId={project.project_id} connected={connectionReady && active} active={shelfActive} selected={pinnedMaterial} onOpen={onPinnedMaterial ? pinMaterial : openMaterials} onManage={() => openMaterials()} onShared={project.conversation_id ? () => openInspector('shared') : undefined} onFailure={onFailure} embedded/></>;
  const inspectorVisible = (view: InspectorView) => visible && collaboration.open && inspectorView === view;
  const activeWorker = worker ? workers.find(item => item.task_id === worker.task_id) ?? worker : null;
  const openWorkerCards = useMemo(() => {
    const byId = new Map(workers.map(item => [item.task_id, item]));
    const cards: WorkerCard[] = [];
    for (const id of openWorkerIds) {
      const found = byId.get(id) ?? (worker?.task_id === id ? worker : undefined);
      if (found) cards.push(found);
    }
    if (activeWorker && !cards.some(item => item.task_id === activeWorker.task_id)) {
      cards.push(activeWorker);
    }
    return cards;
  }, [workers, openWorkerIds, worker, activeWorker]);
  const inspectorTitle = inspectorView === 'progress' ? (project.conversation_id ? '对话进展' : '项目进展')
    : inspectorView === 'usage' ? '用量设置'
    : inspectorView === 'shared' ? '共享成果'
    : inspectorView === 'task' ? '任务详情'
    : inspectorView === 'worker' ? (activeWorker?.current_goal || activeWorker?.goal || '运行详情')
    : inspectorView === 'outputs' ? (runOutputs?.label ? `运行成果 · ${runOutputs.label}` : '运行成果')
    : undefined;
  const inspectorBackLabel = inspectorHistory.current.length ? '返回上一页' : inspectorOpenedFromSidebar.current ? '返回列表' : '收起面板';
  const readingTitle = files.current ? (files.current.target.path.split('/').pop() || files.current.target.path) : (materialReading?.material?.title || '资料阅读');
  const readingReturnView: WorkspaceView = files.current ? 'files' : 'materials';
  const inspector = <>
    {progressOpen && <div className="chat-inspector-page" hidden={inspectorView !== 'progress'} inert={!inspectorVisible('progress')}><ProjectProgress embedded active={inspectorVisible('progress')} api={api} project={project} instances={instances} workers={workers} connected={connected} onClose={closeInspector} onFailure={onFailure} onTask={openTask} onRun={openRun} onOutputs={openOutputs} onMaterial={target => { if (target) (onPinnedMaterial ? pinMaterial : openMaterials)(target); else { showWorkspace('materials'); collaboration.reveal(); } }} onQuestion={openQuestion} onApproval={openApproval} onRecovery={item => item ? setRecoveryItem(item) : setRecovery(true)} onHandoff={() => setHandoffRecovery(true)} onAuthorization={() => openInspector('usage')}/></div>}
    {authorization && <div className="chat-inspector-page" hidden={inspectorView !== 'usage'} inert={!inspectorVisible('usage')}><AuthorizationDialog embedded active={inspectorVisible('usage')} onPendingChange={pendingCallbacks.usage} api={api} configApi={configApi} project={project} instances={instances} connected={connected} onClose={closeInspector} onSaved={next => { committed(next); publishToast({ id: 'chat-configuration-saved', message: '用量设置已保存', tone: 'success' }); }} onFailure={onFailure} onRefresh={refresh}/></div>}
    {sharedMaterialsOpen && <div className="chat-inspector-page" hidden={inspectorView !== 'shared'} inert={!inspectorVisible('shared')}><Suspense fallback={<div className="route-suspense-fallback" aria-busy="true"/>}><SharedMaterialWorkspace embedded visible={inspectorVisible('shared')} onPendingChange={pendingCallbacks.shared} api={api} projectId={project.project_id} conversationName={project.conversation_name} connected={connected} onClose={closeInspector} onFailure={onFailure} onImported={value => (onPinnedMaterial ? pinMaterial : openMaterials)({ material_id: value.material_id, version: value.version })}/></Suspense></div>}
    {taskTarget && <div className="chat-inspector-page" hidden={inspectorView !== 'task'} inert={!inspectorVisible('task')}><ChatTaskDetail key={taskTarget.taskId} embedded visible={inspectorVisible('task')} onPendingChange={pendingCallbacks.task} api={api} projectId={project.project_id} target={taskTarget} instances={instances} connected={connected} onClose={closeInspector} onTask={openTask} onRun={openRun} onRefresh={refresh} onFailure={onFailure} onOpenFile={openWorkspaceFile} onReferenceFile={referenceWorkspaceFile} onConfigureChannels={onConfigureChannels ? configureTaskChannels : undefined}/></div>}
    {worker && <div className="chat-inspector-page" hidden={inspectorView !== 'worker'} inert={!inspectorVisible('worker')}><WorkerDetail key={worker.task_id} embedded visible={inspectorVisible('worker')} onPendingChange={pendingCallbacks.worker} onOutputs={openOutputs} onConfigureChannels={onConfigureChannels ? configureWorkerChannels : undefined} api={api} projectId={project.project_id} project={project} connected={connected} onSnapshot={committed} onTaskManagement={() => openTask(worker.task_id)} worker={activeWorker ?? worker} workers={openWorkerCards} allWorkers={workers} onSelectWorker={card => openWorker(card)} onCloseWorkerTab={closeWorkerTab} onCloseCompletedWorkerTabs={closeCompletedWorkerTabs} initialRunId={workerRun} instances={instances} onClose={closeInspector} onOpenRun={openRun} onOpenQuestion={openQuestion} onOpenApproval={openApproval} onFailure={onFailure} onOpenFile={openWorkspaceFile} onReferenceFile={referenceWorkspaceFile}/></div>}
    {runOutputs && <div className="chat-inspector-page" hidden={inspectorView !== 'outputs'} inert={!inspectorVisible('outputs')}><RunOutputsDialog embedded visible={inspectorVisible('outputs')} onPendingChange={pendingCallbacks.outputs} api={api} projectId={project.project_id} target={runOutputs} connected={connected} onClose={closeInspector} onFailure={onFailure}/></div>}
  </>;
  const modelSessionActive = Boolean(
    modelInstance && (
      modelInstance.instance_id === coordinatorId
        ? Boolean(sessionId || running)
        : workers.some(card => card.instance_id === modelInstance.instance_id && (card.turn_state === 'running' || (card.status === 'running' && card.started && !card.exit)))
    ),
  );
  const modelPendingRestart = Boolean(
    modelInstance && project.instance_restarts?.some(item => item.instance_id === modelInstance.instance_id && Boolean(item.pending || item.request)),
  );
  const installGuideOption = installGuideRuntime ? runtimeOptions.find(item => item.runtime === installGuideRuntime) : undefined;
  async function recheckInstallGuide() {
    if (!connected || installRechecking) return;
    setInstallRechecking(true);
    setInstallDetectionError(undefined);
    invalidateRuntimeCatalogCache();
    try {
      const catalog = await apiRef.current.agentRuntimes({ refresh: true });
      runtimeCatalogCache = { token: apiRef.current.token, fetchedAt: Date.now(), items: catalog.items };
      if (activeRef.current) setRuntimeOptions(catalog.items);
    } catch (error) {
      if (activeRef.current) {
        const apiError = asApiError(error);
        setInstallDetectionError(apiError.message);
        onFailure(apiError);
      }
    } finally {
      if (activeRef.current) setInstallRechecking(false);
    }
  }
  // Keep the header status calm ("执行中") whenever a live assistant turn is already showing detailed delivery/streaming state in the transcript.
  const pausedFallbackHeaderLabel = paused
    ? `${project.conversation_id ? '此对话已暂停' : '项目已暂停'}${pausedQueuedCount > 0 ? ` · ${pausedQueuedCount} 条待投递` : ''}`
    : null;
  const headerCoordinatorLabel =
    paused && pausedQueuedCount > 0 && (coordinatorState === '此对话已暂停' || coordinatorState === '项目已暂停')
      ? `${coordinatorState} · ${pausedQueuedCount} 条待投递`
      : !conversationEmpty
        && QUIET_HEADER_STATES.has(coordinatorState)
        && (running || (!!coordinatorTurn && ACTIVE_TURN_STATES.has(coordinatorTurn.state)) || coordinatorState === '正在投递原生输入')
          ? '执行中'
          : coordinatorState;
  return <EvidenceContext.Provider value={{ owner: { project_id: project.project_id, conversation_id: project.conversation_id ?? 'default' }, locked: interactionLocked || command.locked, open: setEvidenceTarget, drafts: references.value.evidence, cited: citedEvidence, remove: references.remove, add: value => { if (interactionLocked || command.locked || value.reference.owner.project_id !== project.project_id || value.reference.owner.conversation_id !== (project.conversation_id ?? 'default')) return false; const added = references.add(value); if (added) { setMaterialsOpen(false); window.requestAnimationFrame(() => composerInput.current?.focus()); } return added; } }}><div className="chat-workbench-shell"><ChatLayout title={conversationTitle} identity={coordinator && <span className="chat-header-coordinator-badge" title={`主控 · ${coordinator.label}（${instanceRuntimeLabel(coordinator)}）`}><AgentAvatar runtime={coordinator.runtime} className="chat-heading-avatar"/></span>} subtitle={initializing ? '正在载入…' : undefined}
    status={!initializing && (
      coordinator
        ? (unauthorized && project.coordinator_process?.state === 'not_started'
          ? <details className="chat-start-explanation"><summary aria-label="启动说明" title="启动说明"><Info size={16} strokeWidth={1.75}/></summary><CoordinatorProcessLine process={project.coordinator_process}/></details>
          : <CoordinatorStatus label={headerCoordinatorLabel} process={project.coordinator_process} explain={(!!project.coordinator_process?.reason && project.coordinator_process.state !== 'ready') || project.coordinator_process?.state === 'needs_attention'} api={api} projectId={project.project_id} connected={connected} visible={visible} instanceId={project.coordinator?.instance_id} onFailure={onFailure} headerCapture={modelObservation && modelObservation.session === sessionId ? modelObservation.value?.header_capture : null}/>)
        : pausedFallbackHeaderLabel
          ? <span className="conversation-state" data-tone="warning" role="status" title={pausedFallbackHeaderLabel}><i aria-hidden/>{pausedFallbackHeaderLabel}</span>
          : false
    )}
    menuItems={menuItems} menuDisabled={interactionLocked || command.locked || controlCommand.locked || contextLocked}
    executionControls={executionControls} navigationLocked={interactionLocked || command.locked || controlCommand.locked || contextLocked} draftFocusRequest={draftFocusRequest + localDraftFocusRequest}
    summary={<CollaborationSummary compact project={project} workers={workers} runs={feed.feed.runs} instances={instances} connected={connected} initializing={initializing} disabled={interactionLocked || command.locked || controlCommand.locked} onWork={showCollaborationWork} onAttention={() => showPending()}/>}
    navigationControl={navigationControl}
    contextRail={<ChatContextRail
      api={api}
      project={project}
      instances={instances}
      workers={workers}
      runs={feed.feed.runs}
      connected={connected}
      gitStatus={gitStatus}
      onOpenFiles={view => {
        showWorkspace(view === 'changes' ? 'git' : 'files');
        collaboration.reveal();
      }}
      onOpenWorker={card => openWorker(card)}
      onOpenTask={(taskId, runId) => openTask(taskId, runId)}
      onOpenTasksTab={() => {
        showWorkspace('tasks');
        collaboration.reveal();
      }}
      onOpenTeam={() => openConfiguration(() => openTeam())}
      onChooseModel={chooseModel}
      onResolveWorker={resolveWorkerAttention}
      onClose={() => {
        setContextRailOpen(false);
        try { window.localStorage.setItem('prismlab:context-rail-open', 'false'); } catch { /* ignore */ }
      }}
    />}
    contextRailOpen={contextRailOpen}
    onToggleContextRail={toggleContextRail}
    visible={visible} pendingLabel={pendingLabel} onShowPending={() => showPending(false)} collaborationOpen={collaboration.open} onToggleCollaboration={() => { if (!contextLocked) { if (collaboration.open && inspectorView) { setInspectorView(null); inspectorHistory.current = []; } collaboration.toggle(); } }} conversation={conversation} composer={composer} collaboration={panel} material={material} materialFocusRequest={materialFocusRequest} sideView={sideView} onSideView={view => { if (contextLocked) return; setInspectorView(null); inspectorHistory.current = []; setSideView(view); }} files={filesExplorer} diagrams={diagramsPanel} browser={browserPanel} gitView={gitPanel} diagramBadge={diagramCount > 0 ? diagramCount : undefined} browserActive={browserActive} team={team} materials={shelf} workspaceView={workspaceView} onWorkspaceView={showWorkspace} inspector={inspector} inspectorKey={inspectorView} inspectorTitle={inspectorTitle} inspectorBackLabel={inspectorBackLabel} onInspectorBack={closeInspector} readingTitle={readingTitle} readingReturnView={readingReturnView} sidebarOpener={sidebarOpener} taskCount={workers.length} teamCount={new Set([...project.executor_ids, ...(coordinator ? [coordinator.instance_id] : [])]).size}/>
    {confirmProjectStop && <Modal title={project.conversation_id ? '停止此对话' : '停止整个项目'} onClose={() => setConfirmProjectStop(false)} closeDisabled={controlCommand.locked}><div className="modal-body"><p>{project.conversation_id ? `“${project.conversation_name ?? '当前对话'}”的主控和执行者都会停止，已改动的文件不会回滚。` : '本项目的主控和执行者都会停止，已改动的文件不会回滚。'}</p><CommandNotice command={controlCommand} onReview={refresh} connected={connected}/></div>
      <ModalFooter><Button onClick={() => setConfirmProjectStop(false)} disabled={controlCommand.locked}>继续运行</Button><Button variant="danger" busy={controlCommand.busy} onClick={() => control('stop', { kind: 'project' })} disabled={!connected || controlCommand.locked || controlCommand.conflict}>确认停止</Button></ModalFooter></Modal>}
    {agentPicker && <ChatAgentPicker api={api} project={project} instances={instances} connected={connected} anchor={choiceAnchor.current} executorCount={project.executor_ids.length} readyRuntimes={readyRuntimes} onQuickAddRuntime={selectReadyRuntime} onClose={() => setAgentPicker(false)} onSaved={next => { switchFence.current.advanceGeneration(); setAgentPicker(false); committed(next); }} onCreate={() => { setAgentPicker(false); setStarting({ createNew: true }); }} onConfigure={instanceId => { setAgentPicker(false); setStarting({ instanceId }); }} onManage={() => { setAgentPicker(false); openTeam(); }} onRefresh={refresh} onFailure={onFailure}/>}
    {modelInstance && <ChatModelPicker key={modelInstance.instance_id} api={api} configApi={configApi} projectId={project.project_id} instance={modelInstance} instances={instances} source={modelInstance.instance_id === coordinatorId ? source : undefined} sessionActive={modelSessionActive} pendingRestart={modelPendingRestart} connected={connected} anchor={choiceAnchor.current} onClose={() => setModelPicker(null)} onConfigureSource={() => { setModelPicker(null); setNativeProfile(modelInstance.instance_id); }} onSaved={modelSaved} onRefresh={refresh} onFailure={onFailure} trackSettingsCommit={trackSettingsCommit}/>}
    {unifiedPicker && <UnifiedModelPopover
      api={api}
      configApi={configApi}
      project={project}
      instances={instances}
      runtimeOptions={runtimeOptions}
      readyRuntimes={readyRuntimes}
      connected={connected}
      anchor={unifiedPicker.anchor ?? choiceAnchor.current}
      initialFocus={unifiedPicker.focus}
      source={source}
      sessionActive={Boolean(coordinator && project.coordinator_process?.state && project.coordinator_process.state !== 'not_started')}
      pendingRestart={Boolean(coordinatorRestart?.pending)}
      executorCount={project.executor_ids.length}
      onClose={() => setUnifiedPicker(null)}
      onCoordinatorSaved={next => { switchFence.current.advanceGeneration(); setUnifiedPicker(null); committed(next); }}
      onModelSaved={saved => { setUnifiedPicker(null); modelSaved(saved); }}
      onControlsSaved={modelSaved}
      onQuickAddRuntime={runtime => { setUnifiedPicker(null); selectReadyRuntime(runtime); }}
      onOpenInstallGuide={runtime => { setUnifiedPicker(null); setInstallDetectionError(undefined); setInstallGuideRuntime(runtime); }}
      onCreateInstance={() => { setUnifiedPicker(null); setStarting({ createNew: true }); }}
      onConfigureInstance={instanceId => { setUnifiedPicker(null); setStarting({ instanceId }); }}
      onConfigureSource={instanceId => { setUnifiedPicker(null); setNativeProfile(instanceId); }}
      onManageTeam={() => { setUnifiedPicker(null); openTeam(); }}
      onRefresh={refresh}
      onFailure={onFailure}
      trackSettingsCommit={trackSettingsCommit}
    />}
    {effortPopover && coordinator && (
      <EffortPopover
        api={api}
        projectId={project.project_id}
        instance={coordinator}
        catalog={coordinatorCatalog}
        runtime={coordinatorRuntime}
        source={source}
        connected={connected}
        pendingRestart={pendingEffort}
        anchor={effortPopover.anchor ?? choiceAnchor.current}
        onClose={() => setEffortPopover(null)}
        onSaved={saved => modelSaved(saved)}
        onOpenModelPicker={() => {
          const nextAnchor = effortPopover.modelAnchor ?? effortPopover.anchor ?? choiceAnchor.current;
          setEffortPopover(null);
          openConfiguration(() => {
            choiceAnchor.current = nextAnchor;
            setUnifiedPicker({ focus: 'model', anchor: nextAnchor });
          });
        }}
        onFailure={onFailure}
        trackSettingsCommit={trackSettingsCommit}
      />
    )}
    {installGuideRuntime && <AgentInstallDialog
      key={installGuideRuntime}
      api={api}
      runtime={installGuideRuntime}
      name={installGuideOption?.display_name ?? runtimeLabel(installGuideRuntime)}
      connected={connected}
      found={installGuideOption?.detection.status === 'found'}
      blocked={installGuideOption?.launch.state === 'blocked'}
      checking={installRechecking}
      detectionError={installDetectionError}
      reason={installGuideOption?.launch.state === 'blocked' ? installGuideOption.launch.reason : installGuideOption?.detection.reason}
      onRecheck={() => { void recheckInstallGuide(); }}
      onClose={() => { setInstallGuideRuntime(null); setInstallDetectionError(undefined); }}
    />}
    {starting && <CoordinatorStart active={configurationFlow !== 'start'} navigationError={configurationError} onManageChannels={onConfigureChannels ? instance => configureChannels('start', instance) : undefined} api={api} project={project} instances={instances} connected={connected} initialInstanceId={starting.instanceId} initialRuntime={starting.runtime} initialMode={startMode} createNew={starting.createNew} onClose={() => setStarting(null)} onProgress={committed} onRefresh={refresh} onFailure={onFailure}/>}
    {sourceInstance && <InstanceSourceDialog active={configurationFlow !== 'source'} navigationError={configurationError} onManageChannels={onConfigureChannels ? () => configureChannels('source', sourceInstance) : undefined} api={api} projectId={project.project_id} instance={sourceInstance} connected={connected} onClose={() => setNativeProfile(null)} onSaved={() => { setNativeProfile(null); invalidateAndRefresh(); }} onFailure={onFailure} onRefresh={refresh}/>}
    {recovery && <RecoveryDialog api={api} project={project} coordinatorLabel={coordinator?.label ?? '当前主控'} connected={connected} onClose={() => setRecovery(false)} onSaved={next => { setRecovery(false); committed(next); }} onFailure={onFailure} onRefresh={refresh} onAuthorize={() => { setRecovery(false); openInspector('usage'); }}/>}
    {recoveryItem && <SessionRecoveryDialog api={api} project={project} item={recoveryItem} instances={instances} connected={connected} onClose={() => setRecoveryItem(null)} onSaved={next => { setRecoveryItem(null); committed(next); }} onRefresh={refresh} onFailure={onFailure}/>}
    {handoffRecovery && <CoordinatorHandoffRecovery api={api} project={project} instances={instances} connected={connected} onClose={() => setHandoffRecovery(false)} onSaved={next => { setHandoffRecovery(false); committed(next); }} onFailure={onFailure}/>}
    {!questionInline && questionPanel}
    {resourcePicker && <ResourcePicker api={api} projectId={project.project_id} connected={connected} open anchor={resourcePicker.anchor} onClose={() => setResourcePicker(null)} onSelectResource={insertResource}/>}
    {approval && <ApprovalDialog api={api} project={project} approval={approval} instances={instances} connected={connected} onClose={() => setApproval(null)} onSaved={next => { setApproval(null); committed(next); }} onSnapshot={update} onFailure={onFailure} onTaskManagement={taskId => { setApproval(null); openTask(taskId); }}/>}
    {materialsOpen && <MaterialWorkspace api={api} projectId={project.project_id} projectName={project.conversation_name ?? project.name} connected={connected} instances={instances} workers={workers} initial={materialTarget} onClose={() => setMaterialsOpen(false)} onOpenRun={openRun} onPin={onPinnedMaterial ? pinMaterial : undefined} onFailure={onFailure}/>}
    {evidenceTarget && <EvidenceSourceDialog api={api} projectId={project.project_id} reference={evidenceTarget} connected={connected} onClose={() => setEvidenceTarget(null)} onFailure={onFailure} onOpenMaterial={onPinnedMaterial ? pinMaterial : openMaterials}/>}
    {conversationTeamOpen && (
      <ConversationTeamDrawer
        api={api}
        projectId={project.project_id}
        open={conversationTeamOpen}
        connected={connected}
        disabled={interactionLocked || command.locked}
        onClose={() => setConversationTeamOpen(false)}
        onChanged={view => {
          setTeamScope(view.scope);
          invalidateAndRefresh();
        }}
        onOpenGlobalTeamSettings={onOpenGlobalTeamSettings ? () => {
          setConversationTeamOpen(false);
          onOpenGlobalTeamSettings();
        } : undefined}
        onFailure={onFailure}
      />
    )}
    <ToastHost fallback/>
  </div></EvidenceContext.Provider>;
}

/** Members travel only while their `@label` is still in the sent text; a removed name is plain text again. */
function messageReferences(value: DraftReferences | undefined, text: string) {
  const members = activeMentions(text, value?.members ?? []);
  return { ...(value?.evidence.length ? { evidence_refs: value.evidence.map(item => item.reference) } : {}), ...(value?.resources.length ? { resource_refs: value.resources } : {}), ...(members.length ? { member_refs: members } : {}), ...(value?.files?.length ? { file_refs: value.files } : {}) };
}
