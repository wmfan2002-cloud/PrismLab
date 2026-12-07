export type BrowserCandidate = {
  id: string;
  label: string;
  path: string;
};

export type BrowserControlMode = 'shared' | 'human_takeover';

export type BrowserViewportPreset = 'desktop' | 'tablet' | 'mobile';

export type BrowserViewportConfig = {
  preset: BrowserViewportPreset;
  width: number;
  height: number;
  device_scale_factor: number;
};

export const VIEWPORT_PRESETS: Record<BrowserViewportPreset, BrowserViewportConfig & { label: string }> = {
  desktop: { preset: 'desktop', label: '桌面', width: 1280, height: 800, device_scale_factor: 1 },
  tablet: { preset: 'tablet', label: '平板', width: 768, height: 1024, device_scale_factor: 2 },
  mobile: { preset: 'mobile', label: '手机', width: 390, height: 844, device_scale_factor: 2 },
};

export type BrowserRect = {
  x: number;
  y: number;
  width: number;
  height: number;
};

export type BrowserRectTuple = [number, number, number, number];

export type BrowserTabSummary = {
  id: string;
  title: string;
  url: string;
  loading?: boolean;
  can_go_back?: boolean;
  can_go_forward?: boolean;
  viewport_preset?: BrowserViewportPreset;
  viewport_width?: number;
  viewport_height?: number;
  agent_active?: boolean;
  agent_label?: string | null;
  error_count?: number;
  console_count?: number;
  network_count?: number;
  console_seq?: number;
  network_seq?: number;
};

export type BrowserDialogKind = 'alert' | 'confirm' | 'prompt' | 'beforeunload' | (string & {});

export type BrowserDialog = {
  tab_id: string;
  kind: BrowserDialogKind;
  message: string;
  default_prompt?: string | null;
};

export type BrowserStatus = {
  available: boolean;
  browsers: BrowserCandidate[];
  running: boolean;
  control_mode: BrowserControlMode;
  active_tab_id: string | null;
  tabs: BrowserTabSummary[];
  pending_dialog?: BrowserDialog | null;
  last_agent_action?: BrowserAgentAction | null;
  allowed_origins: string[];
};

export type BrowserFrame = {
  tab_id: string;
  seq: number;
  session_id: number | string;
  width: number;
  height: number;
  device_width: number;
  device_height: number;
  jpeg_base64: string;
};

export type BrowserAgentActionPhase = 'running' | 'done' | 'error';

export type BrowserAgentAction = {
  tab_id: string;
  actor_label: string;
  tool: string;
  summary: string;
  rect?: BrowserRect | BrowserRectTuple | null;
  phase?: BrowserAgentActionPhase;
  timestamp_ms: number;
};

export type BrowserActionLedgerEntry = {
  id: string;
  tab_id: string;
  actor_label: string;
  tool: string;
  summary: string;
  phase: BrowserAgentActionPhase;
  rect?: BrowserRect | null;
  timestamp_ms: number;
  updated_at_ms?: number;
};

export type BrowserActionLedgerPhaseFilter = 'all' | BrowserAgentActionPhase;

export type BrowserDesignIntent = {
  id: string;
  label: string;
  instruction: string;
};

export type ConsoleLevel = 'error' | 'warn' | 'warning' | 'log' | 'info' | 'debug' | (string & {});

export type ConsoleEntry = {
  id?: string;
  seq?: number;
  tab_id?: string;
  level: ConsoleLevel;
  text: string;
  source?: string | null;
  url?: string | null;
  line?: number | null;
  column?: number | null;
  timestamp_ms: number;
};

export type NetworkEntry = {
  id?: string;
  request_id?: string;
  tab_id?: string;
  method: string;
  url: string;
  path?: string | null;
  status?: number | null;
  status_text?: string | null;
  resource_type?: string | null;
  failed?: boolean;
  error_text?: string | null;
  duration_ms?: number | null;
  timestamp_ms: number;
};

export type BrowserDiagnosticEvent =
  | { kind: 'console' | 'exception'; tab_id?: string; entry?: ConsoleEntry; console_count?: number; console_seq?: number; error_count?: number; cleared?: boolean }
  | { kind: 'network'; tab_id?: string; entry?: NetworkEntry; network_count?: number; network_seq?: number; error_count?: number; cleared?: boolean }
  | { kind: 'all'; tab_id?: string; console_count?: number; console_seq?: number; network_count?: number; network_seq?: number; error_count?: number; cleared?: boolean };

export type BrowserDiagnosticsResponse = {
  console: ConsoleEntry[];
  network: NetworkEntry[];
};

export type BrowserHistoryAction = 'back' | 'forward' | 'reload' | 'hard_reload' | 'stop';

export type BrowserInputKind = 'click' | 'dblclick' | 'move' | 'down' | 'up' | 'wheel' | 'key' | 'text';

export type BrowserMouseButton = 'left' | 'middle' | 'right';

export type BrowserInputPayload = {
  kind: BrowserInputKind;
  x?: number;
  y?: number;
  button?: BrowserMouseButton;
  click_count?: number;
  delta_x?: number;
  delta_y?: number;
  key?: string;
  code?: string;
  text?: string;
  modifiers?: number;
};

export type BrowserPickResult = {
  selector: string;
  tag: string;
  text: string;
  outer_html_excerpt: string;
  rect: BrowserRect;
  computed_styles?: Record<string, string> | null;
  screenshot_path?: string | null;
  crop_base64?: string | null;
};

export type BrowserPickedReference = {
  id: string;
  tab_id: string;
  page_url: string;
  page_title: string;
  picked_at_ms: number;
  note: string;
  crop_data_url?: string | null;
  result: BrowserPickResult;
};

export type BrowserScreenshotResult = {
  path?: string | null;
  url: string;
  title: string;
  width: number;
  height: number;
  bytes: number;
};

export type BrowserAttachment = {
  path: string;
  title: string;
  url: string;
  width: number;
  height: number;
  bytes: number;
};

export type BrowserStreamState = 'idle' | 'connecting' | 'live' | 'reconnecting' | 'error';

export type BrowserPanelProps = {
  projectId: string;
  conversationId?: string | null;
  visible?: boolean;
  /** Optional auth token override; defaults to the session token saved by `api.ts`. */
  token?: string;
  /** Optional custom fetch transport (primarily for testing). */
  transport?: typeof fetch;
  /** Called after capturing a PNG screenshot into workspace `attachments/`. */
  onAttachToChat?: (attachment: BrowserAttachment) => void;
  /** Called when inserting picked DOM element references into the chat composer. */
  onCiteToChat?: (text: string, attachmentPaths: string[]) => void;
  /** Called when sending console or network diagnostics to the assistant. */
  onSendErrorToChat?: (text: string) => void;
  /** Optional callback when sending the factual action ledger markdown to the assistant. */
  onSendActionLedgerToChat?: (text: string) => void;
  /** Called whenever the browser session transitions between active (running with tabs) and idle. */
  onActiveChange?: (active: boolean) => void;
};
