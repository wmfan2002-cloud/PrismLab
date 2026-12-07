import { useState } from 'react';
import {
  FileCheck2,
  GitCompare,
  Lightbulb,
  Workflow,
  type LucideIcon,
} from 'lucide-react';
import { Prism } from '../ui';
import AgentAvatar from './AgentAvatar';

export type WelcomeStarterIconKey = 'workflow' | 'idea' | 'compare' | 'review';

export type WelcomeStarter = {
  id?: string;
  title: string;
  subtitle?: string;
  prompt: string;
  icon?: LucideIcon | WelcomeStarterIconKey;
};

export type ReadyAgentChip = {
  runtime: string;
  label: string;
  experimental?: boolean;
  selected?: boolean;
};

export type ConversationWelcomeProps = {
  title?: string;
  /** Retained for backwards compatibility with callers; omitted in the calm simplified welcome. */
  lead?: string;
  starters?: readonly WelcomeStarter[];
  onStart?: (prompt: string) => void;
  /** Drop-in alias for existing `ChatLayout.tsx` callers. */
  onPrompt?: (prompt: string) => void;
  disabled?: boolean;
  readyAgents?: readonly ReadyAgentChip[];
  onSelectReadyAgent?: (runtime: string) => void;
};

const STARTER_ICON_MAP: Record<WelcomeStarterIconKey, LucideIcon> = {
  workflow: Workflow,
  idea: Lightbulb,
  compare: GitCompare,
  review: FileCheck2,
};

const FALLBACK_ICONS: readonly LucideIcon[] = [Workflow, Lightbulb, GitCompare, FileCheck2];

export const DEFAULT_WELCOME_TITLE = '告诉我目标，剩下的交给团队。';

export const DEFAULT_WELCOME_STARTERS: readonly WelcomeStarter[] = [
  {
    id: 'collaborate',
    title: '拆分任务',
    subtitle: '拆解并行任务',
    prompt: '请先了解当前项目，把工作拆成可以并行的任务，分给协作助手推进，并把结果汇总给我。',
    icon: Workflow,
  },
  {
    id: 'idea',
    title: '讨论研究想法',
    subtitle: '梳理可行性与切入点',
    prompt: '我有一个研究想法，想先和你讨论它是否值得验证。',
    icon: Lightbulb,
  },
  {
    id: 'compare',
    title: '比较技术路线',
    subtitle: '权衡方案与依据',
    prompt: '请比较可行的技术路线，给出推荐与依据，并制定实现和实验计划。',
    icon: GitCompare,
  },
  {
    id: 'review',
    title: '整理研究成果',
    subtitle: '核对证据与待补项',
    prompt: '请整理现有结果与证据，找出报告或论文中需要补充和修改的内容。',
    icon: FileCheck2,
  },
];

function resolveStarterIcon(icon: WelcomeStarter['icon'], index: number): LucideIcon {
  if (!icon) return FALLBACK_ICONS[index % FALLBACK_ICONS.length];
  if (typeof icon === 'string') return STARTER_ICON_MAP[icon] ?? FALLBACK_ICONS[index % FALLBACK_ICONS.length];
  return icon;
}

/**
 * Calm empty-conversation invitation: refined Prism emblem, concise headline, optional 1-click ready-agent chips,
 * and a compact single-row starter strip. Clicking a starter only fills the composer draft; nothing is sent automatically.
 */
export function ConversationWelcome({
  title = DEFAULT_WELCOME_TITLE,
  lead,
  starters = DEFAULT_WELCOME_STARTERS,
  onStart,
  onPrompt,
  disabled = false,
  readyAgents,
  onSelectReadyAgent,
}: ConversationWelcomeProps) {
  const selectPrompt = onStart ?? onPrompt;
  const [expanded, setExpanded] = useState(false);
  const allReady = readyAgents ?? [];
  const MAX_COMPACT = 4;
  const visibleReady = expanded || allReady.length <= MAX_COMPACT + 1
    ? allReady
    : allReady.slice(0, MAX_COMPACT);
  const hiddenCount = Math.max(0, allReady.length - visibleReady.length);
  const trimmedLead = lead?.trim();

  return (
    <div
      className="conversation-welcome welcome-upgraded"
      data-has-ready={allReady.length > 0 ? 'true' : undefined}
    >
      <div className="conversation-welcome-header">
        <div className="conversation-welcome-mark welcome-emblem" aria-hidden="true">
          <Prism />
        </div>
        <h2>{title}</h2>
        {trimmedLead && <p className="welcome-lead">{trimmedLead}</p>}
      </div>
      {allReady.length > 0 && (
        <div className="welcome-ready-agents" role="group" aria-label="本机已就绪的 Agent">
          <div className="welcome-ready-chips">
            {visibleReady.map(agent => (
              <button
                key={agent.runtime}
                type="button"
                className={`welcome-ready-chip${agent.selected ? ' is-selected' : ''}`}
                aria-pressed={agent.selected ? true : undefined}
                disabled={disabled || !onSelectReadyAgent}
                onClick={() => onSelectReadyAgent?.(agent.runtime)}
              >
                <AgentAvatar runtime={agent.runtime} className="welcome-ready-avatar" />
                <span className="welcome-ready-name">{agent.label}</span>
                {agent.selected && <span className="welcome-ready-dot" aria-hidden="true" />}
              </button>
            ))}
            {hiddenCount > 0 && (
              <button
                type="button"
                className="welcome-ready-chip welcome-ready-more"
                onClick={() => setExpanded(true)}
              >
                +{hiddenCount} 更多
              </button>
            )}
          </div>
        </div>
      )}
      <div className="conversation-starters welcome-starter-chips" role="group" aria-label="填写消息示例">
        {starters.map((starter, index) => {
          const Icon = resolveStarterIcon(starter.icon, index);
          return (
            <button
              key={starter.id ?? `${starter.title}-${index}`}
              type="button"
              className="conversation-starter-chip"
              disabled={disabled}
              title={starter.subtitle || starter.prompt}
              onClick={() => selectPrompt?.(starter.prompt)}
            >
              <span className="welcome-starter-icon" aria-hidden="true">
                <Icon size={14} strokeWidth={1.75} className="conversation-starter-chip-icon" />
              </span>
              <span className="welcome-starter-label">{starter.title}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

export default ConversationWelcome;
