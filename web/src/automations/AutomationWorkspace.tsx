import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent } from 'react';
import {
  CalendarClock,
  Check,
  ChevronDown,
  Clock,
  ExternalLink,
  FileSearch,
  FlaskConical,
  PencilLine,
  Play,
  Plus,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { ApiClient, asApiError, type ApiError } from '../api';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import type { Project, RuntimeOption } from '../chat/types';
import { TeamPresetsApi } from '../teams/api';
import type { TeamPreset } from '../teams/types';
import {
  Button,
  EmptyState,
  ErrorState,
  Field,
  IconButton,
  Modal,
  ModalFooter,
  Notice,
  Skeleton,
  StatusChip,
  Tag,
  TextButton,
  publishToast,
  type ChipTone,
} from '../ui';
import { AutomationsApi } from './api';
import type {
  AutomationControlMode,
  AutomationInput,
  AutomationRunRecord,
  AutomationSchedule,
  AutomationSessionMode,
  AutomationTask,
} from './types';

export interface AutomationWorkspaceProps {
  token: string;
  connected: boolean;
  projects: readonly Project[];
  onOpenConversation?: (projectId: string, conversationId: string) => void;
  onFailure?: (err: ApiError) => void;
  /** Optional injected clients for testing. */
  automationsApi?: AutomationsApi;
  teamPresetsApi?: TeamPresetsApi;
  runtimeClient?: Pick<ApiClient, 'agentRuntimes'>;
}

type WorkspaceTab = 'tasks' | 'templates';

type ExtendedAutomationFields = {
  team_preset_id?: string | null;
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
};

type ExtendedTeamPresetFields = {
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
};

type ExtendedRunFields = {
  project_id?: string | null;
};

type AutomationTemplate = {
  id: string;
  name: string;
  description: string;
  schedule: AutomationSchedule;
  schedule_expression: string;
  session_mode: AutomationSessionMode;
  control_mode: AutomationControlMode;
  prompt: string;
  icon: 'inspect' | 'summary' | 'test' | 'paper';
};

type EditorDraft = {
  name: string;
  description: string;
  prompt: string;
  projectId: string;
  sessionMode: AutomationSessionMode;
  teamPresetId: string;
  coordinatorRuntime: string;
  coordinatorModel: string;
  controlMode: AutomationControlMode;
  schedule: AutomationSchedule;
  time: string;
  weekDays: number[];
  hourlyEvery: number;
  intervalValue: number;
  intervalUnit: 'm' | 'h';
  onceAt: string;
  cronExpr: string;
  enabled: boolean;
};

const SCHEDULE_OPTIONS: readonly { value: AutomationSchedule; label: string }[] = [
  { value: 'daily', label: '每天' },
  { value: 'weekdays', label: '工作日' },
  { value: 'weekly', label: '每周' },
  { value: 'hourly', label: '每小时' },
  { value: 'interval', label: '自定义间隔' },
  { value: 'once', label: '单次定时' },
  { value: 'cron', label: 'Cron 表达式' },
  { value: 'manual', label: '仅手动' },
];

// Monday-first weekday ordering for CJK readers.
const WEEKDAY_ITEMS: readonly { day: number; short: string; label: string }[] = [
  { day: 1, short: '一', label: '周一' },
  { day: 2, short: '二', label: '周二' },
  { day: 3, short: '三', label: '周三' },
  { day: 4, short: '四', label: '周四' },
  { day: 5, short: '五', label: '周五' },
  { day: 6, short: '六', label: '周六' },
  { day: 0, short: '日', label: '周日' },
];

const HOURLY_CHOICES = [1, 2, 3, 4, 6, 8, 12] as const;

const RUN_STATUS_META: Record<string, { label: string; tone: ChipTone }> = {
  queued: { label: '排队中', tone: 'neutral' },
  started: { label: '已启动', tone: 'teal' },
  running: { label: '运行中', tone: 'teal' },
  succeeded: { label: '已完成', tone: 'green' },
  completed: { label: '已完成', tone: 'green' },
  failed: { label: '失败', tone: 'red' },
  skipped: { label: '已跳过', tone: 'muted' },
  missed: { label: '已错过', tone: 'amber' },
  awaiting_approval: { label: '待批准', tone: 'amber' },
  cancelled: { label: '已取消', tone: 'muted' },
};

export const AUTOMATION_TEMPLATES: readonly AutomationTemplate[] = [
  {
    id: 'daily-project-inspect',
    name: '每日项目巡检',
    description: '汇总最近提交、未完成任务、阻塞问题与关键指标，输出简明晨报。',
    schedule: 'daily',
    schedule_expression: '09:00',
    session_mode: 'new_conversation',
    control_mode: 'automatic',
    prompt:
      '请对当前项目进行每日例行巡检：1）检查最近 24 小时内的代码改动与未提交文件；2）梳理待处理任务和阻塞点；3）用要点列出今天最值得优先推进的 3 件事及潜在风险。',
    icon: 'inspect',
  },
  {
    id: 'weekly-progress-summary',
    name: '每周进度与成果汇总',
    description: '整理本周完成项、实验结果变化与下周优先级建议，便于同步复盘。',
    schedule: 'weekly',
    schedule_expression: '5@17:30',
    session_mode: 'new_conversation',
    control_mode: 'automatic',
    prompt:
      '请汇总本周项目进展与阶段性成果：1）列出已完成的核心改动、验证记录和产出文件；2）总结实验或指标的关键对比结论；3）列出尚未闭环的遗留问题与下周建议排期。',
    icon: 'summary',
  },
  {
    id: 'regression-test-monitor',
    name: '回归测试监控',
    description: '工作日定时检查核心测试与类型健康度，发现异常即定位首个回归点。',
    schedule: 'weekdays',
    schedule_expression: '08:30',
    session_mode: 'reuse_conversation',
    control_mode: 'fine',
    prompt:
      '请执行项目的核心回归测试与静态检查：若全部通过，仅回复一行通过摘要；若出现失败，请定位最先触发失败的改动范围、复现命令与最小修复建议，等待确认后再改动代码。',
    icon: 'test',
  },
  {
    id: 'literature-watch',
    name: '论文文献跟踪',
    description: '每周检索研究主题的新论文与基准动态，提炼方法差异与可复用思路。',
    schedule: 'weekly',
    schedule_expression: '1@10:00',
    session_mode: 'new_conversation',
    control_mode: 'automatic',
    prompt:
      '请围绕当前项目的研究主题整理过去一周值得关注的新论文、开源实现与基准更新：每篇给出核心假设、方法亮点、与现有方案的对比以及是否建议纳入项目参考资料。',
    icon: 'paper',
  },
];

function readAutomationExt(task: AutomationTask): ExtendedAutomationFields {
  return task as AutomationTask & ExtendedAutomationFields;
}

function readRunExt(run: AutomationRunRecord): ExtendedRunFields {
  return run as AutomationRunRecord & ExtendedRunFields;
}

function defaultOnceValue(): string {
  const target = new Date(Date.now() + 60 * 60 * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${target.getFullYear()}-${pad(target.getMonth() + 1)}-${pad(target.getDate())}T${pad(target.getHours())}:00`;
}

function normalizeDateTimeLocal(raw?: string | null): string {
  if (!raw) return defaultOnceValue();
  const trimmed = raw.trim();
  if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(trimmed)) {
    return trimmed.slice(0, 16);
  }
  const parsed = Date.parse(trimmed);
  if (!Number.isNaN(parsed)) {
    const dt = new Date(parsed);
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${dt.getFullYear()}-${pad(dt.getMonth() + 1)}-${pad(dt.getDate())}T${pad(dt.getHours())}:${pad(dt.getMinutes())}`;
  }
  return defaultOnceValue();
}

function parseWeekdayToken(token: string): number | null {
  const lower = token.trim().toLowerCase();
  if (/^[0-6]$/.test(lower)) return Number(lower);
  const map: Record<string, number> = {
    sun: 0,
    mon: 1,
    tue: 2,
    wed: 3,
    thu: 4,
    fri: 5,
    sat: 6,
  };
  return lower in map ? map[lower] : null;
}

function parseScheduleParts(schedule: AutomationSchedule, expression?: string | null) {
  const expr = (expression ?? '').trim();
  let time = '09:00';
  let weekDays: number[] = [1];
  let hourlyEvery = 1;
  let intervalValue = 30;
  let intervalUnit: 'm' | 'h' = 'm';
  let onceAt = defaultOnceValue();
  let cronExpr = '0 9 * * 1-5';

  if (schedule === 'daily' || schedule === 'weekdays') {
    if (/^\d{2}:\d{2}$/.test(expr)) time = expr;
  } else if (schedule === 'weekly') {
    const [dayPart, timePart] = expr.split('@');
    if (timePart && /^\d{2}:\d{2}$/.test(timePart.trim())) {
      time = timePart.trim();
    }
    const parsedDays = (dayPart ?? '')
      .split(',')
      .map(parseWeekdayToken)
      .filter((day): day is number => day !== null);
    if (parsedDays.length > 0) {
      weekDays = Array.from(new Set(parsedDays));
    }
  } else if (schedule === 'hourly') {
    const match = expr.match(/(\d+)/);
    if (match) {
      const value = Number(match[1]);
      if (value >= 1 && value <= 24) hourlyEvery = value;
    }
  } else if (schedule === 'interval') {
    const match = expr.match(/^(\d+)\s*([mh])?$/i);
    if (match) {
      const value = Number(match[1]);
      if (value >= 1) intervalValue = value;
      intervalUnit = match[2]?.toLowerCase() === 'h' ? 'h' : 'm';
    }
  } else if (schedule === 'once') {
    onceAt = normalizeDateTimeLocal(expr);
  } else if (schedule === 'cron') {
    if (expr) cronExpr = expr;
  }

  return { time, weekDays, hourlyEvery, intervalValue, intervalUnit, onceAt, cronExpr };
}

function buildScheduleExpression(draft: EditorDraft): string | null {
  switch (draft.schedule) {
    case 'manual':
      return null;
    case 'daily':
    case 'weekdays':
      return draft.time || '09:00';
    case 'weekly': {
      const ordered = WEEKDAY_ITEMS.map(item => item.day).filter(day =>
        draft.weekDays.includes(day),
      );
      return `${ordered.join(',')}@${draft.time || '09:00'}`;
    }
    case 'hourly':
      return `${Math.max(1, draft.hourlyEvery)}h`;
    case 'interval':
      return `${Math.max(1, draft.intervalValue)}${draft.intervalUnit}`;
    case 'once':
      return draft.onceAt.trim() || defaultOnceValue();
    case 'cron':
      return draft.cronExpr.trim();
  }
}

export function formatScheduleSummary(
  schedule: AutomationSchedule,
  expression?: string | null,
): string {
  const parts = parseScheduleParts(schedule, expression);
  switch (schedule) {
    case 'manual':
      return '仅手动触发';
    case 'daily':
      return `每天 ${parts.time}`;
    case 'weekdays':
      return `工作日 ${parts.time}`;
    case 'weekly': {
      const names = WEEKDAY_ITEMS.filter(item => parts.weekDays.includes(item.day)).map(
        item => item.short,
      );
      return `每周${names.join('、') || '一'} ${parts.time}`;
    }
    case 'hourly':
      return parts.hourlyEvery === 1 ? '每小时' : `每 ${parts.hourlyEvery} 小时`;
    case 'interval':
      return parts.intervalUnit === 'h'
        ? `每隔 ${parts.intervalValue} 小时`
        : `每隔 ${parts.intervalValue} 分钟`;
    case 'once':
      return `单次 · ${formatCompactDateTime(expression)}`;
    case 'cron':
      return `Cron · ${expression?.trim() || '未设置'}`;
  }
}

function formatCompactDateTime(iso?: string | null): string {
  if (!iso) return '—';
  const parsed = Date.parse(iso);
  if (Number.isNaN(parsed)) return iso;
  const date = new Date(parsed);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function makeEmptyDraft(defaultProjectId = ''): EditorDraft {
  return {
    name: '',
    description: '',
    prompt: '',
    projectId: defaultProjectId,
    sessionMode: 'new_conversation',
    teamPresetId: '',
    coordinatorRuntime: '',
    coordinatorModel: '',
    controlMode: 'automatic',
    schedule: 'daily',
    time: '09:00',
    weekDays: [1],
    hourlyEvery: 1,
    intervalValue: 30,
    intervalUnit: 'm',
    onceAt: defaultOnceValue(),
    cronExpr: '0 9 * * 1-5',
    enabled: true,
  };
}

function draftFromTask(task: AutomationTask): EditorDraft {
  const ext = readAutomationExt(task);
  const parts = parseScheduleParts(task.schedule, task.schedule_expression);
  return {
    name: task.name,
    description: task.description ?? '',
    prompt: task.prompt,
    projectId: task.project_id ?? '',
    sessionMode: task.session_mode,
    teamPresetId: ext.team_preset_id ?? '',
    coordinatorRuntime: ext.coordinator_runtime ?? '',
    coordinatorModel: (task.coordinator_model ?? ext.coordinator_model)?.trim() ?? '',
    controlMode: task.control_mode,
    schedule: task.schedule,
    ...parts,
    enabled: task.enabled,
  };
}

function draftFromTemplate(template: AutomationTemplate, defaultProjectId = ''): EditorDraft {
  const parts = parseScheduleParts(template.schedule, template.schedule_expression);
  return {
    ...makeEmptyDraft(defaultProjectId),
    name: template.name,
    description: template.description,
    prompt: template.prompt,
    sessionMode: template.session_mode,
    controlMode: template.control_mode,
    schedule: template.schedule,
    ...parts,
    enabled: true,
  };
}

function renderTemplateIcon(icon: AutomationTemplate['icon']) {
  switch (icon) {
    case 'inspect':
      return <FileSearch size={16} strokeWidth={1.75} aria-hidden="true" />;
    case 'summary':
      return <Sparkles size={16} strokeWidth={1.75} aria-hidden="true" />;
    case 'test':
      return <ShieldCheck size={16} strokeWidth={1.75} aria-hidden="true" />;
    case 'paper':
      return <FlaskConical size={16} strokeWidth={1.75} aria-hidden="true" />;
  }
}

export function AutomationWorkspace({
  token,
  connected,
  projects,
  onOpenConversation,
  onFailure,
  automationsApi: injectedAutomationsApi,
  teamPresetsApi: injectedTeamPresetsApi,
  runtimeClient: injectedRuntimeClient,
}: AutomationWorkspaceProps) {
  const baseId = useId();
  const automationsApi = useMemo(
    () => injectedAutomationsApi ?? new AutomationsApi(token),
    [injectedAutomationsApi, token],
  );
  const teamPresetsApi = useMemo(
    () => injectedTeamPresetsApi ?? new TeamPresetsApi(token),
    [injectedTeamPresetsApi, token],
  );
  const runtimeClient = useMemo(
    () => injectedRuntimeClient ?? new ApiClient(token),
    [injectedRuntimeClient, token],
  );

  const failureRef = useRef(onFailure);
  failureRef.current = onFailure;

  const [tab, setTab] = useState<WorkspaceTab>('tasks');
  const [tasks, setTasks] = useState<AutomationTask[]>([]);
  const [runs, setRuns] = useState<AutomationRunRecord[]>([]);
  const [presets, setPresets] = useState<TeamPreset[]>([]);
  const [runtimes, setRuntimes] = useState<RuntimeOption[]>([]);

  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [loadError, setLoadError] = useState('');

  const [expandedTaskIds, setExpandedTaskIds] = useState<Record<string, boolean>>({});
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [runningTaskId, setRunningTaskId] = useState<string | null>(null);

  const [editorOpen, setEditorOpen] = useState(false);
  const [editingTask, setEditingTask] = useState<AutomationTask | null>(null);
  const [draft, setDraft] = useState<EditorDraft>(() => makeEmptyDraft());
  const [saving, setSaving] = useState(false);
  const [editorError, setEditorError] = useState('');

  const [deleteTarget, setDeleteTarget] = useState<AutomationTask | null>(null);
  const [deleting, setDeleting] = useState(false);

  const regularProjects = useMemo(
    () => projects.filter(project => !project.is_scratch),
    [projects],
  );
  const scratchProjectId = useMemo(
    () => projects.find(project => project.is_scratch)?.project_id ?? '',
    [projects],
  );
  const projectById = useMemo(() => {
    const map = new Map<string, Project>();
    for (const project of projects) map.set(project.project_id, project);
    return map;
  }, [projects]);
  const presetById = useMemo(() => {
    const map = new Map<string, TeamPreset>();
    for (const preset of presets) map.set(preset.id, preset);
    return map;
  }, [presets]);
  const runtimeLabelById = useMemo(() => {
    const map = new Map<string, string>();
    for (const runtime of runtimes) map.set(runtime.runtime, runtime.display_name);
    return map;
  }, [runtimes]);

  const runsByAutomationId = useMemo(() => {
    const grouped = new Map<string, AutomationRunRecord[]>();
    for (const run of runs) {
      const bucket = grouped.get(run.automation_id);
      if (bucket) bucket.push(run);
      else grouped.set(run.automation_id, [run]);
    }
    for (const bucket of grouped.values()) {
      bucket.sort((a, b) => {
        const aMs = Date.parse(a.started_at ?? a.created_at ?? '') || 0;
        const bMs = Date.parse(b.started_at ?? b.created_at ?? '') || 0;
        return bMs - aMs;
      });
    }
    return grouped;
  }, [runs]);

  const unreadCount = useMemo(
    () => tasks.filter(task => task.unread).length,
    [tasks],
  );

  const loadData = useCallback(
    async (quiet = false, signal?: AbortSignal) => {
      if (!connected) {
        setLoading(false);
        return;
      }
      if (quiet) setRefreshing(true);
      else setLoading(true);
      setLoadError('');
      try {
        const [automationsRes, presetsRes, runtimesRes] = await Promise.all([
          automationsApi.list(signal),
          teamPresetsApi.list(signal).catch(() => ({ default_preset_id: null, items: [] as TeamPreset[] })),
          runtimeClient.agentRuntimes().catch(() => ({ items: [] as RuntimeOption[], diagnostics: [] })),
        ]);
        if (signal?.aborted) return;
        setTasks(automationsRes.items);
        setRuns(automationsRes.runs);
        setPresets(presetsRes.items);
        setRuntimes(runtimesRes.items);
      } catch (error) {
        if (signal?.aborted) return;
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) {
          failureRef.current?.(apiError);
        }
        setLoadError(apiError.message);
      } finally {
        if (!signal?.aborted) {
          setLoading(false);
          setRefreshing(false);
        }
      }
    },
    [automationsApi, teamPresetsApi, runtimeClient, connected],
  );

  useEffect(() => {
    const controller = new AbortController();
    void loadData(false, controller.signal);
    return () => controller.abort();
  }, [loadData]);

  const markTaskRead = useCallback(
    async (task: AutomationTask) => {
      if (!task.unread || !connected) return;
      setTasks(current =>
        current.map(item => (item.id === task.id ? { ...item, unread: false } : item)),
      );
      try {
        const updated = await automationsApi.markRead(task.id);
        setTasks(current => current.map(item => (item.id === updated.id ? updated : item)));
      } catch {
        // Non-blocking read receipt; leave UI responsive.
      }
    },
    [automationsApi, connected],
  );

  const toggleExpanded = useCallback(
    (task: AutomationTask) => {
      const nextExpanded = !expandedTaskIds[task.id];
      setExpandedTaskIds(current => ({ ...current, [task.id]: nextExpanded }));
      if (nextExpanded && task.unread) {
        void markTaskRead(task);
      }
    },
    [expandedTaskIds, markTaskRead],
  );

  const handleToggleEnabled = useCallback(
    async (task: AutomationTask, enabled: boolean) => {
      if (!connected || busyTaskId === task.id) return;
      setBusyTaskId(task.id);
      setTasks(current =>
        current.map(item => (item.id === task.id ? { ...item, enabled } : item)),
      );
      try {
        const updated = await automationsApi.toggle(task.id, enabled);
        setTasks(current => current.map(item => (item.id === updated.id ? updated : item)));
        publishToast({
          id: `automation-toggle-${task.id}`,
          message: enabled ? `已启用「${task.name}」` : `已暂停「${task.name}」`,
          tone: 'success',
          durationMs: 2200,
        });
      } catch (error) {
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
        setTasks(current => current.map(item => (item.id === task.id ? task : item)));
        publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
      } finally {
        setBusyTaskId(current => (current === task.id ? null : current));
      }
    },
    [automationsApi, busyTaskId, connected],
  );

  const handleRunNow = useCallback(
    async (task: AutomationTask) => {
      if (!connected || runningTaskId === task.id) return;
      setRunningTaskId(task.id);
      try {
        const record = await automationsApi.runNow(task.id);
        setRuns(current => [record, ...current.filter(item => item.id !== record.id)]);
        setExpandedTaskIds(current => ({ ...current, [task.id]: true }));
        publishToast({
          id: `automation-run-${task.id}`,
          message:
            task.control_mode === 'fine'
              ? `已触发「${task.name}」，精细模式将等待批准`
              : `已触发「${task.name}」立即运行`,
          tone: 'info',
          durationMs: 2800,
        });
      } catch (error) {
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
        publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
      } finally {
        setRunningTaskId(current => (current === task.id ? null : current));
      }
    },
    [automationsApi, connected, runningTaskId],
  );

  const openCreateModal = useCallback((template?: AutomationTemplate) => {
    setEditingTask(null);
    setEditorError('');
    setDraft(template ? draftFromTemplate(template) : makeEmptyDraft());
    setEditorOpen(true);
  }, []);

  const openEditModal = useCallback((task: AutomationTask) => {
    setEditingTask(task);
    setEditorError('');
    setDraft(draftFromTask(task));
    setEditorOpen(true);
  }, []);

  const closeEditor = useCallback(() => {
    if (saving) return;
    setEditorOpen(false);
    setEditingTask(null);
    setEditorError('');
  }, [saving]);

  const toggleWeekDay = useCallback((day: number) => {
    setDraft(current => {
      const exists = current.weekDays.includes(day);
      const nextDays = exists
        ? current.weekDays.filter(item => item !== day)
        : [...current.weekDays, day];
      return { ...current, weekDays: nextDays };
    });
  }, []);

  const draftScheduleValid = useMemo(() => {
    if (draft.schedule === 'weekly') return draft.weekDays.length > 0;
    if (draft.schedule === 'cron') return draft.cronExpr.trim().length > 0;
    if (draft.schedule === 'once') return draft.onceAt.trim().length > 0;
    if (draft.schedule === 'interval') return Number.isFinite(draft.intervalValue) && draft.intervalValue >= 1;
    return true;
  }, [draft.schedule, draft.weekDays, draft.cronExpr, draft.onceAt, draft.intervalValue]);

  const canSaveDraft =
    connected &&
    !saving &&
    draft.name.trim().length > 0 &&
    draft.prompt.trim().length > 0 &&
    draftScheduleValid;

  const handleSaveEditor = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (!canSaveDraft) return;
      setSaving(true);
      setEditorError('');
      const payload: AutomationInput & ExtendedAutomationFields = {
        name: draft.name.trim(),
        description: draft.description.trim() || null,
        prompt: draft.prompt.trim(),
        project_id: draft.projectId || null,
        session_mode: draft.sessionMode,
        control_mode: draft.controlMode,
        schedule: draft.schedule,
        schedule_expression: buildScheduleExpression(draft),
        enabled: draft.enabled,
        team_preset_id: draft.teamPresetId || null,
        coordinator_runtime: draft.coordinatorRuntime || null,
        coordinator_model: draft.coordinatorModel.trim() || null,
      };
      try {
        if (editingTask) {
          const updated = await automationsApi.update(editingTask.id, payload);
          setTasks(current => current.map(item => (item.id === updated.id ? updated : item)));
          publishToast({ message: `已更新「${updated.name}」`, tone: 'success', durationMs: 2200 });
        } else {
          const created = await automationsApi.create(payload);
          setTasks(current => [created, ...current]);
          setTab('tasks');
          publishToast({ message: `已创建自动化任务「${created.name}」`, tone: 'success', durationMs: 2400 });
        }
        setEditorOpen(false);
        setEditingTask(null);
      } catch (error) {
        const apiError = asApiError(error);
        if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
        setEditorError(apiError.message);
      } finally {
        setSaving(false);
      }
    },
    [automationsApi, canSaveDraft, draft, editingTask],
  );

  const handleConfirmDelete = useCallback(async () => {
    if (!deleteTarget || deleting) return;
    const target = deleteTarget;
    setDeleting(true);
    try {
      await automationsApi.remove(target.id);
      setTasks(current => current.filter(item => item.id !== target.id));
      setRuns(current => current.filter(item => item.automation_id !== target.id));
      setDeleteTarget(null);
      publishToast({ message: `已删除「${target.name}」`, tone: 'success', durationMs: 2200 });
    } catch (error) {
      const apiError = asApiError(error);
      if (apiError.status === 401 || apiError.status === 0) failureRef.current?.(apiError);
      publishToast({ message: apiError.message, tone: 'error', durationMs: 3600 });
    } finally {
      setDeleting(false);
    }
  }, [automationsApi, deleteTarget, deleting]);

  const sortedRuntimes = useMemo(() => {
    return [...runtimes].sort((a, b) => {
      const aFound = a.detection.status === 'found' ? 0 : 1;
      const bFound = b.detection.status === 'found' ? 0 : 1;
      if (aFound !== bFound) return aFound - bFound;
      return a.display_name.localeCompare(b.display_name);
    });
  }, [runtimes]);

  const editorEffectiveCoordinatorModel = useMemo(() => {
    const direct = draft.coordinatorModel.trim();
    if (direct) return direct;
    if (!draft.teamPresetId) return null;
    const preset = presetById.get(draft.teamPresetId) as
      | (TeamPreset & ExtendedTeamPresetFields)
      | undefined;
    return preset?.coordinator_model?.trim() || null;
  }, [draft.coordinatorModel, draft.teamPresetId, presetById]);

  return (
    <section className="automation-workspace" aria-label="自动化工作台">
      <div className="automation-workspace-inner">
        <header className="page-header automation-header">
          <div className="page-header-text">
            <h1>自动化</h1>
            <p>
              按计划在本地自动拉起协作任务与巡检流程；支持周期调度、单次定时与随时手动触发，运行记录与对应对话保持可追踪。
            </p>
          </div>
          <div className="page-header-actions">
            <IconButton
              size="sm"
              label="刷新自动化列表"
              icon={<RefreshCw size={14} strokeWidth={1.75} className={refreshing ? 'spin' : undefined} />}
              disabled={!connected || loading || refreshing}
              onClick={() => void loadData(true)}
            />
            <Button
              variant="primary"
              size="sm"
              icon={<Plus size={14} strokeWidth={1.75} aria-hidden="true" />}
              disabled={!connected}
              onClick={() => openCreateModal()}
            >
              新建自动化任务
            </Button>
          </div>
        </header>

        <div className="tabs automation-tabs" role="tablist" aria-label="自动化视图">
          <button
            type="button"
            role="tab"
            id={`${baseId}-tab-tasks`}
            aria-selected={tab === 'tasks'}
            aria-controls={`${baseId}-panel-tasks`}
            onClick={() => setTab('tasks')}
          >
            <CalendarClock size={14} strokeWidth={1.75} aria-hidden="true" />
            定时任务
            <span className="tabular-nums">{tasks.length}</span>
            {unreadCount > 0 && (
              <span className="automation-tab-unread tabular-nums" aria-label={`${unreadCount} 项未读`}>
                {unreadCount} 未读
              </span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            id={`${baseId}-tab-templates`}
            aria-selected={tab === 'templates'}
            aria-controls={`${baseId}-panel-templates`}
            onClick={() => setTab('templates')}
          >
            <Sparkles size={14} strokeWidth={1.75} aria-hidden="true" />
            常用模板
            <span className="tabular-nums">{AUTOMATION_TEMPLATES.length}</span>
          </button>
        </div>

        {!connected && (
          <Notice tone="warning" title="本地服务未连接">
            连接恢复后即可查看、启用或触发自动化任务。
          </Notice>
        )}

        {tab === 'tasks' ? (
          <div
            role="tabpanel"
            id={`${baseId}-panel-tasks`}
            aria-labelledby={`${baseId}-tab-tasks`}
            className="automation-panel"
          >
            {loading ? (
              <div className="automation-skeleton-card panel">
                <Skeleton label="正在读取自动化任务" lines={4} />
              </div>
            ) : loadError ? (
              <ErrorState
                title="自动化任务没有载入"
                detail={loadError}
                onRetry={() => void loadData(false)}
              >
                本地服务暂时没有返回定时任务列表，请确认服务仍在运行后重试。
              </ErrorState>
            ) : tasks.length === 0 ? (
              <EmptyState
                icon={<CalendarClock size={22} strokeWidth={1.75} />}
                title="还没有自动化任务"
                action={
                  <div className="button-row">
                    <Button
                      variant="primary"
                      size="sm"
                      icon={<Plus size={14} strokeWidth={1.75} aria-hidden="true" />}
                      disabled={!connected}
                      onClick={() => openCreateModal()}
                    >
                      新建自动化任务
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() => setTab('templates')}
                    >
                      查看常用模板
                    </Button>
                  </div>
                }
              >
                设定每天巡检、每周汇总或回归测试监控后，PrismLab 会按计划拉起独立或复用对话执行。
              </EmptyState>
            ) : (
              <ul className="automation-list" aria-label="定时任务列表">
                {tasks.map(task => {
                  const ext = readAutomationExt(task);
                  const taskRuns = runsByAutomationId.get(task.id) ?? [];
                  const latestRun = taskRuns[0] ?? null;
                  const latestMeta = latestRun
                    ? RUN_STATUS_META[latestRun.status] ?? { label: latestRun.status, tone: 'neutral' as ChipTone }
                    : null;
                  const projectName = task.project_id
                    ? projectById.get(task.project_id)?.name ?? task.project_id
                    : '独立对话';
                  const linkedPreset = ext.team_preset_id
                    ? (presetById.get(ext.team_preset_id) as
                        | (TeamPreset & ExtendedTeamPresetFields)
                        | undefined) ?? null
                    : null;
                  const presetName = ext.team_preset_id
                    ? linkedPreset?.name ?? ext.team_preset_id
                    : null;
                  const coordinatorRuntime =
                    (task.coordinator_runtime ?? ext.coordinator_runtime)?.trim() || null;
                  const coordinatorName = coordinatorRuntime
                    ? runtimeLabelById.get(coordinatorRuntime) ?? coordinatorRuntime
                    : null;
                  const coordinatorModel =
                    (task.coordinator_model ?? ext.coordinator_model)?.trim() ||
                    linkedPreset?.coordinator_model?.trim() ||
                    null;
                  const isExpanded = Boolean(expandedTaskIds[task.id]);
                  const runsRegionId = `${baseId}-runs-${task.id}`;

                  return (
                    <li key={task.id} className="automation-list-item">
                      <article
                        className="automation-card"
                        data-enabled={task.enabled ? 'true' : 'false'}
                        data-unread={task.unread ? 'true' : 'false'}
                      >
                        <div className="automation-card-top">
                          <div className="automation-card-heading">
                            <div className="automation-card-title-row">
                              <h2 className="automation-card-title">{task.name}</h2>
                              {task.unread && <StatusChip tone="teal" dot>新结果</StatusChip>}
                              {!task.enabled && <Tag>已暂停</Tag>}
                            </div>
                            <div className="automation-card-tags">
                              <span className="automation-schedule-pill">
                                <Clock size={12} strokeWidth={1.75} aria-hidden="true" />
                                {formatScheduleSummary(task.schedule, task.schedule_expression)}
                              </span>
                              <Tag>{projectName}</Tag>
                              <Tag>
                                {task.session_mode === 'reuse_conversation' ? '复用对话' : '每次新建对话'}
                              </Tag>
                              <Tag>{task.control_mode === 'fine' ? '精细模式' : '自动模式'}</Tag>
                              {presetName && <Tag>团队：{presetName}</Tag>}
                              {coordinatorName && <Tag>主控：{coordinatorName}</Tag>}
                              {coordinatorModel && (
                                <span
                                  className="automation-model-pill automation-mono"
                                  title={`主控模型：${coordinatorModel}`}
                                >
                                  <ModelBrandIcon
                                    model={coordinatorModel}
                                    size={12}
                                    fallback="none"
                                    className="automation-model-brand-icon"
                                  />
                                  <span className="automation-model-pill-text">
                                    {coordinatorModel}
                                  </span>
                                </span>
                              )}
                            </div>
                          </div>

                          <div className="automation-card-controls">
                            <label className="automation-switch-wrap">
                              <input
                                type="checkbox"
                                className="switch"
                                role="switch"
                                aria-label={`启用 ${task.name}`}
                                aria-checked={task.enabled}
                                checked={task.enabled}
                                disabled={!connected || busyTaskId === task.id}
                                onChange={event => void handleToggleEnabled(task, event.target.checked)}
                              />
                            </label>
                            <Button
                              size="sm"
                              variant="secondary"
                              icon={<Play size={14} strokeWidth={1.75} aria-hidden="true" />}
                              busy={runningTaskId === task.id}
                              disabled={!connected || runningTaskId === task.id}
                              onClick={() => void handleRunNow(task)}
                            >
                              立即运行
                            </Button>
                            <IconButton
                              size="sm"
                              label={`编辑 ${task.name}`}
                              icon={<PencilLine size={14} strokeWidth={1.75} />}
                              disabled={!connected}
                              onClick={() => openEditModal(task)}
                            />
                            <IconButton
                              size="sm"
                              className="danger-text"
                              label={`删除 ${task.name}`}
                              icon={<Trash2 size={14} strokeWidth={1.75} />}
                              disabled={!connected}
                              onClick={() => setDeleteTarget(task)}
                            />
                          </div>
                        </div>

                        {task.description && (
                          <p className="automation-card-description">{task.description}</p>
                        )}
                        <p className="automation-card-prompt">{task.prompt}</p>

                        <div className="automation-card-footer">
                          <div className="meta">
                            <span>下次运行：{formatCompactDateTime(task.next_run_at)}</span>
                            <span>上次运行：{formatCompactDateTime(task.last_run_at)}</span>
                            {latestMeta && (
                              <StatusChip tone={latestMeta.tone} dot>
                                {latestMeta.label}
                              </StatusChip>
                            )}
                          </div>

                          <div className="automation-card-footer-actions">
                            {task.unread && (
                              <TextButton
                                disabled={!connected}
                                onClick={() => void markTaskRead(task)}
                              >
                                <Check size={14} strokeWidth={1.75} aria-hidden="true" />
                                标为已读
                              </TextButton>
                            )}
                            <button
                              type="button"
                              className="automation-runs-toggle"
                              aria-expanded={isExpanded}
                              aria-controls={runsRegionId}
                              onClick={() => toggleExpanded(task)}
                            >
                              <span>运行记录（{taskRuns.length}）</span>
                              <ChevronDown
                                size={14}
                                strokeWidth={1.75}
                                className="automation-runs-chevron"
                                aria-hidden="true"
                              />
                            </button>
                          </div>
                        </div>

                        {isExpanded && (
                          <div id={runsRegionId} className="automation-runs">
                            {taskRuns.length === 0 ? (
                              <p className="automation-runs-empty">
                                尚未产生运行记录。可点击「立即运行」进行首次验证。
                              </p>
                            ) : (
                              <ul className="automation-runs-list" aria-label={`${task.name} 运行记录`}>
                                {taskRuns.map(run => {
                                  const statusMeta = RUN_STATUS_META[run.status] ?? {
                                    label: run.status,
                                    tone: 'neutral' as ChipTone,
                                  };
                                  const runExt = readRunExt(run);
                                  const targetProjectId =
                                    runExt.project_id ?? task.project_id ?? scratchProjectId;
                                  const canJump = Boolean(
                                    onOpenConversation && run.conversation_id && targetProjectId,
                                  );

                                  return (
                                    <li key={run.id} className="automation-run-row">
                                      <div className="automation-run-main">
                                        <StatusChip tone={statusMeta.tone} dot>
                                          {statusMeta.label}
                                        </StatusChip>
                                        <span className="automation-run-time tabular-nums">
                                          开始：{formatCompactDateTime(run.started_at ?? run.created_at)}
                                        </span>
                                        {run.finished_at && (
                                          <span className="automation-run-time tabular-nums">
                                            结束：{formatCompactDateTime(run.finished_at)}
                                          </span>
                                        )}
                                        {run.error && (
                                          <span className="automation-run-error" title={run.error}>
                                            {run.error}
                                          </span>
                                        )}
                                      </div>
                                      {canJump && run.conversation_id && (
                                        <Button
                                          size="sm"
                                          variant="quiet"
                                          icon={<ExternalLink size={14} strokeWidth={1.75} aria-hidden="true" />}
                                          onClick={() => {
                                            if (task.unread) void markTaskRead(task);
                                            onOpenConversation?.(targetProjectId, run.conversation_id!);
                                          }}
                                        >
                                          打开对话
                                        </Button>
                                      )}
                                    </li>
                                  );
                                })}
                              </ul>
                            )}
                          </div>
                        )}
                      </article>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        ) : (
          <div
            role="tabpanel"
            id={`${baseId}-panel-templates`}
            aria-labelledby={`${baseId}-tab-templates`}
            className="automation-panel"
          >
            <ul className="automation-template-grid" aria-label="常用自动化模板">
              {AUTOMATION_TEMPLATES.map(template => (
                <li key={template.id} className="automation-template-item">
                  <article className="automation-template-card">
                    <div className="automation-template-head">
                      <span className="icon-tile">{renderTemplateIcon(template.icon)}</span>
                      <div className="automation-template-title-wrap">
                        <h2>{template.name}</h2>
                        <span className="automation-schedule-pill">
                          <Clock size={12} strokeWidth={1.75} aria-hidden="true" />
                          {formatScheduleSummary(template.schedule, template.schedule_expression)}
                        </span>
                      </div>
                    </div>
                    <p className="automation-template-desc">{template.description}</p>
                    <p className="automation-template-prompt">{template.prompt}</p>
                    <div className="automation-template-foot">
                      <div className="automation-template-tags">
                        <Tag>
                          {template.session_mode === 'reuse_conversation' ? '复用对话' : '每次新建对话'}
                        </Tag>
                        <Tag>{template.control_mode === 'fine' ? '精细模式' : '自动模式'}</Tag>
                      </div>
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={!connected}
                        onClick={() => openCreateModal(template)}
                      >
                        使用此模板
                      </Button>
                    </div>
                  </article>
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>

      {editorOpen && (
        <Modal
          title={editingTask ? '编辑自动化任务' : '新建自动化任务'}
          subtitle="配置触发计划、目标项目与协作指令，保存后由本地服务负责调度与运行记录。"
          wide
          trackWork={false}
          closeDisabled={saving}
          onClose={closeEditor}
        >
          <form className="editor-form" onSubmit={event => void handleSaveEditor(event)}>
            <div className="modal-body">
              <div className="form-fields">
                {editorError && (
                  <Notice tone="error" compact role="alert">
                    {editorError}
                  </Notice>
                )}

                <Field label="标题">
                  <input
                    type="text"
                    className="input"
                    data-autofocus
                    required
                    maxLength={120}
                    placeholder="例如：每日项目巡检"
                    value={draft.name}
                    disabled={saving}
                    onChange={event => setDraft(current => ({ ...current, name: event.target.value }))}
                  />
                </Field>

                <Field label="任务指令（Prompt）" hint="触发时作为首条消息交给主控执行">
                  <textarea
                    className="textarea"
                    rows={4}
                    required
                    placeholder="清晰描述检查范围、期望产出与遇到问题时的处理方式…"
                    value={draft.prompt}
                    disabled={saving}
                    onChange={event => setDraft(current => ({ ...current, prompt: event.target.value }))}
                  />
                </Field>

                <div className="field-columns">
                  <Field label="目标项目">
                    <select
                      className="select"
                      value={draft.projectId}
                      disabled={saving}
                      onChange={event =>
                        setDraft(current => ({ ...current, projectId: event.target.value }))
                      }
                    >
                      <option value="">未选择项目（独立对话）</option>
                      {regularProjects.map(project => (
                        <option key={project.project_id} value={project.project_id}>
                          {project.name}
                        </option>
                      ))}
                    </select>
                  </Field>

                  <div className="field">
                    <span>会话方式</span>
                    <div className="segmented fill" role="radiogroup" aria-label="会话方式">
                      <button
                        type="button"
                        role="radio"
                        aria-checked={draft.sessionMode === 'new_conversation'}
                        disabled={saving}
                        onClick={() =>
                          setDraft(current => ({ ...current, sessionMode: 'new_conversation' }))
                        }
                      >
                        每次新建对话
                      </button>
                      <button
                        type="button"
                        role="radio"
                        aria-checked={draft.sessionMode === 'reuse_conversation'}
                        disabled={saving}
                        onClick={() =>
                          setDraft(current => ({ ...current, sessionMode: 'reuse_conversation' }))
                        }
                      >
                        复用同一对话
                      </button>
                    </div>
                  </div>
                </div>

                <div className="field-columns">
                  <Field label="协作团队预设" hint="可选">
                    <select
                      className="select"
                      value={draft.teamPresetId}
                      disabled={saving}
                      onChange={event =>
                        setDraft(current => ({ ...current, teamPresetId: event.target.value }))
                      }
                    >
                      <option value="">沿用默认团队</option>
                      {presets.map(preset => (
                        <option key={preset.id} value={preset.id}>
                          {preset.name}
                        </option>
                      ))}
                    </select>
                  </Field>

                  <Field label="主控 Agent" hint="可选">
                    <select
                      className="select"
                      value={draft.coordinatorRuntime}
                      disabled={saving}
                      onChange={event =>
                        setDraft(current => ({
                          ...current,
                          coordinatorRuntime: event.target.value,
                          coordinatorModel:
                            event.target.value === current.coordinatorRuntime
                              ? current.coordinatorModel
                              : '',
                        }))
                      }
                    >
                      <option value="">自动 / 沿用团队默认</option>
                      {sortedRuntimes.map(runtime => (
                        <option key={runtime.runtime} value={runtime.runtime}>
                          {runtime.display_name}
                          {runtime.detection.status === 'found' ? '' : '（未检测到）'}
                        </option>
                      ))}
                    </select>
                  </Field>
                </div>

                {editorEffectiveCoordinatorModel && (
                  <div className="automation-editor-model-preview">
                    <span className="automation-editor-model-label">主控模型</span>
                    <span
                      className="automation-model-pill automation-mono"
                      title={`主控模型：${editorEffectiveCoordinatorModel}`}
                    >
                      <ModelBrandIcon
                        model={editorEffectiveCoordinatorModel}
                        size={12}
                        fallback="none"
                        className="automation-model-brand-icon"
                      />
                      <span className="automation-model-pill-text">
                        {editorEffectiveCoordinatorModel}
                      </span>
                    </span>
                  </div>
                )}

                <div className="field">
                  <span>控制模式</span>
                  <div className="segmented" role="radiogroup" aria-label="控制模式">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={draft.controlMode === 'automatic'}
                      disabled={saving}
                      onClick={() =>
                        setDraft(current => ({ ...current, controlMode: 'automatic' }))
                      }
                    >
                      自动模式
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={draft.controlMode === 'fine'}
                      disabled={saving}
                      onClick={() => setDraft(current => ({ ...current, controlMode: 'fine' }))}
                    >
                      精细模式
                    </button>
                  </div>
                  {draft.controlMode === 'fine' && (
                    <Notice tone="info" compact>
                      精细模式下，计划时间到达时不会直接自动执行改动或外部命令，Lab 会生成待批准提醒，等你确认后再继续推进。
                    </Notice>
                  )}
                </div>

                <div className="automation-schedule-builder">
                  <span className="automation-schedule-label">触发计划</span>
                  <div className="automation-schedule-kinds" role="radiogroup" aria-label="触发频率">
                    {SCHEDULE_OPTIONS.map(option => (
                      <button
                        key={option.value}
                        type="button"
                        role="radio"
                        className="automation-kind-chip"
                        aria-checked={draft.schedule === option.value}
                        disabled={saving}
                        onClick={() =>
                          setDraft(current => ({ ...current, schedule: option.value }))
                        }
                      >
                        {option.label}
                      </button>
                    ))}
                  </div>

                  {(draft.schedule === 'daily' || draft.schedule === 'weekdays') && (
                    <div className="automation-schedule-detail">
                      <Field label="触发时间">
                        <input
                          type="time"
                          className="input automation-time-input"
                          value={draft.time}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({ ...current, time: event.target.value }))
                          }
                        />
                      </Field>
                    </div>
                  )}

                  {draft.schedule === 'weekly' && (
                    <div className="automation-schedule-detail">
                      <div className="automation-weekday-group" role="group" aria-label="选择星期">
                        {WEEKDAY_ITEMS.map(item => {
                          const selected = draft.weekDays.includes(item.day);
                          return (
                            <button
                              key={item.day}
                              type="button"
                              className="automation-weekday-btn"
                              aria-pressed={selected}
                              aria-label={item.label}
                              disabled={saving}
                              onClick={() => toggleWeekDay(item.day)}
                            >
                              {item.short}
                            </button>
                          );
                        })}
                      </div>
                      <Field label="触发时间">
                        <input
                          type="time"
                          className="input automation-time-input"
                          value={draft.time}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({ ...current, time: event.target.value }))
                          }
                        />
                      </Field>
                      {draft.weekDays.length === 0 && (
                        <p className="automation-validation-hint" role="alert">
                          请至少选择一天。
                        </p>
                      )}
                    </div>
                  )}

                  {draft.schedule === 'hourly' && (
                    <div className="automation-schedule-detail">
                      <Field label="每间隔">
                        <select
                          className="select automation-time-input"
                          value={String(draft.hourlyEvery)}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({
                              ...current,
                              hourlyEvery: Number(event.target.value) || 1,
                            }))
                          }
                        >
                          {HOURLY_CHOICES.map(hours => (
                            <option key={hours} value={String(hours)}>
                              每 {hours} 小时
                            </option>
                          ))}
                        </select>
                      </Field>
                    </div>
                  )}

                  {draft.schedule === 'interval' && (
                    <div className="automation-schedule-detail automation-interval-row">
                      <Field label="间隔数值">
                        <input
                          type="number"
                          min={1}
                          max={720}
                          className="input automation-time-input"
                          value={draft.intervalValue}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({
                              ...current,
                              intervalValue: Math.max(1, Number(event.target.value) || 1),
                            }))
                          }
                        />
                      </Field>
                      <Field label="单位">
                        <select
                          className="select automation-time-input"
                          value={draft.intervalUnit}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({
                              ...current,
                              intervalUnit: event.target.value === 'h' ? 'h' : 'm',
                            }))
                          }
                        >
                          <option value="m">分钟</option>
                          <option value="h">小时</option>
                        </select>
                      </Field>
                    </div>
                  )}

                  {draft.schedule === 'once' && (
                    <div className="automation-schedule-detail">
                      <Field label="执行日期与时间">
                        <input
                          type="datetime-local"
                          className="input"
                          value={draft.onceAt}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({ ...current, onceAt: event.target.value }))
                          }
                        />
                      </Field>
                    </div>
                  )}

                  {draft.schedule === 'cron' && (
                    <div className="automation-schedule-detail">
                      <Field label="Cron 表达式" hint="标准 5 段：分 时 日 月 周">
                        <input
                          type="text"
                          className="input automation-mono"
                          placeholder="0 9 * * 1-5"
                          value={draft.cronExpr}
                          disabled={saving}
                          onChange={event =>
                            setDraft(current => ({ ...current, cronExpr: event.target.value }))
                          }
                        />
                      </Field>
                    </div>
                  )}

                  {draft.schedule === 'manual' && (
                    <p className="choice-help">
                      不会按时间自动触发，仅在你点击「立即运行」时启动。
                    </p>
                  )}
                </div>

                <label className="automation-enable-row">
                  <input
                    type="checkbox"
                    className="switch"
                    role="switch"
                    aria-checked={draft.enabled}
                    checked={draft.enabled}
                    disabled={saving}
                    onChange={event =>
                      setDraft(current => ({ ...current, enabled: event.target.checked }))
                    }
                  />
                  <span>保存后保持启用状态</span>
                </label>
              </div>
            </div>

            <ModalFooter
              context={`计划预览：${formatScheduleSummary(draft.schedule, buildScheduleExpression(draft))}`}
            >
              <Button variant="secondary" disabled={saving} onClick={closeEditor}>
                取消
              </Button>
              <Button variant="primary" type="submit" busy={saving} disabled={!canSaveDraft}>
                {editingTask ? '保存修改' : '创建任务'}
              </Button>
            </ModalFooter>
          </form>
        </Modal>
      )}

      {deleteTarget && (
        <Modal
          title="删除自动化任务"
          subtitle={deleteTarget.name}
          className="confirm-dialog"
          trackWork={false}
          dismissButton={false}
          closeDisabled={deleting}
          onClose={() => {
            if (!deleting) setDeleteTarget(null);
          }}
        >
          <div className="modal-body">
            <p className="automation-confirm-copy">
              删除后将停止该任务的定时调度并移除任务定义；已生成的协作对话与工作区文件不会受到影响。
            </p>
          </div>
          <ModalFooter>
            <Button
              variant="secondary"
              data-autofocus
              disabled={deleting}
              onClick={() => setDeleteTarget(null)}
            >
              取消
            </Button>
            <Button
              variant="danger"
              busy={deleting}
              disabled={deleting}
              onClick={() => void handleConfirmDelete()}
            >
              确认删除
            </Button>
          </ModalFooter>
        </Modal>
      )}
    </section>
  );
}

export default AutomationWorkspace;
