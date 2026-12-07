export type PaneMode = 'dock' | 'split' | 'studio' | 'full';
export type WorkspaceLayoutView = 'tasks' | 'files' | 'diagrams' | 'browser' | 'materials' | 'team' | 'git' | 'reading';
export type WorkspaceLayout = {
  open: boolean;
  view: WorkspaceLayoutView;
  width: number;
  paneMode?: PaneMode;
};

const KEY = 'prismlab:saved-workspace-layout';
const PANE_MODE_KEY = 'prismlab:pane-mode';

const VALID_VIEWS: readonly WorkspaceLayoutView[] = ['tasks', 'files', 'diagrams', 'browser', 'materials', 'team', 'git', 'reading'];
const VALID_PANE_MODES: readonly PaneMode[] = ['dock', 'split', 'studio', 'full'];

export function isPaneMode(value: unknown): value is PaneMode {
  return typeof value === 'string' && (VALID_PANE_MODES as readonly string[]).includes(value);
}

export function readPaneMode(): PaneMode {
  try {
    const raw = localStorage.getItem(PANE_MODE_KEY);
    return isPaneMode(raw) ? raw : 'dock';
  } catch {
    return 'dock';
  }
}

export function savePaneMode(mode: PaneMode): boolean {
  try {
    localStorage.setItem(PANE_MODE_KEY, mode);
    return true;
  } catch {
    return false;
  }
}

/** Layouts contain display choices, never material identities or command state. */
export function readWorkspaceLayout(): WorkspaceLayout | null {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
    const value = raw as Record<string, unknown>;
    if (
      typeof value.open !== 'boolean'
      || typeof value.view !== 'string'
      || !(VALID_VIEWS as readonly string[]).includes(value.view)
      || typeof value.width !== 'number'
      || !Number.isFinite(value.width)
    ) {
      return null;
    }
    const layout: WorkspaceLayout = {
      open: value.open,
      view: value.view as WorkspaceLayoutView,
      width: Math.max(320, Math.min(840, value.width)),
    };
    if (isPaneMode(value.paneMode)) layout.paneMode = value.paneMode;
    return layout;
  } catch {
    return null;
  }
}

export function saveWorkspaceLayout(value: WorkspaceLayout): boolean {
  try {
    localStorage.setItem(KEY, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}

export const WORKSPACE_LAYOUT_REQUEST = 'prismlab:workspace-layout';
export type WorkspaceLayoutAction =
  | 'focus'
  | 'tasks'
  | 'files'
  | 'diagrams'
  | 'browser'
  | 'materials'
  | 'team'
  | 'git'
  | 'dock'
  | 'split'
  | 'studio'
  | 'full'
  | 'save'
  | 'restore';

const VALID_ACTIONS: readonly WorkspaceLayoutAction[] = [
  'focus',
  'tasks',
  'files',
  'diagrams',
  'browser',
  'materials',
  'team',
  'git',
  'dock',
  'split',
  'studio',
  'full',
  'save',
  'restore',
];

export function isWorkspaceLayoutAction(value: unknown): value is WorkspaceLayoutAction {
  return typeof value === 'string' && (VALID_ACTIONS as readonly string[]).includes(value);
}

export function requestWorkspaceLayout(action: WorkspaceLayoutAction): boolean {
  return !window.dispatchEvent(new CustomEvent(WORKSPACE_LAYOUT_REQUEST, { detail: action, cancelable: true }));
}
