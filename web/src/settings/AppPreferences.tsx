import {
  Activity,
  AppWindow,
  Bell,
  BookOpen,
  Check,
  Code2,
  Columns2,
  Download,
  Eye,
  Gauge,
  Layers,
  LayoutGrid,
  LogOut,
  Monitor,
  Moon,
  Orbit,
  Palette,
  PanelBottom,
  PanelLeft,
  Pin,
  Power,
  RefreshCw,
  RotateCcw,
  Server,
  Sparkles,
  Sun,
  Type,
  Volume2,
  Wand2,
  Zap,
  ZoomIn,
} from 'lucide-react';
import type { ReactNode } from 'react';
import { Button, Notice } from '../ui';
import { playNotificationChime } from '../conversations/notificationSound';
import { useNotifyWhenAway } from '../conversations/useAttentionNotices';
import { SHORTCUTS, shortcutLabel } from '../search/commands';
import { LabExitButton } from '../LabLifecycle';
import { AppUpdateSettingsRow, type AppUpdateApi } from '../shell/AppUpdateControl';
import { ConnectionState, type Connection } from '../shell/Connection';
import type { SidebarUtilityRoute } from '../shell/WorkspaceTreeSidebar';
import {
  DEFAULT_PREFERENCES,
  UI_ZOOM_MAX,
  UI_ZOOM_MIN,
  UI_ZOOM_STEP,
  clampUiZoom,
  useAppPreferences,
  useDesktopShellCapabilities,
  useIsDesktopShell,
  type ActivityTrailMode,
  type AppPreferences as Preferences,
  type CloseBehavior,
  type CodeFontPreference,
  type CodeFontSize,
  type ComposerSkin,
  type DensityScale,
  type KeepAwakeMode,
  type NotificationCategory,
  type SidebarBeamMode,
  type SurfaceLight,
  type ThemePreset,
  type ToolDetailMode,
  type VisualFxPalette,
} from './preferences';

export type AppPreferencesSection =
  | 'all'
  | 'general'
  | 'appearance'
  | 'reading'
  | 'notifications'
  | 'shortcuts'
  | 'system';

export type AppPreferencesSystemProps = {
  api?: AppUpdateApi | null;
  connectionStatus?: Connection;
  active?: boolean;
  refreshing?: boolean;
  onRefresh?: () => void;
  onExportDiagnostics?: () => void;
  diagnosticBusy?: boolean;
  hasActiveProject?: boolean;
  supportsMultiConversation?: boolean;
  /** Retained on the prop contract for caller compatibility; workbench jump tiles are no longer rendered in settings. */
  onNavigateWorkbench?: (target: SidebarUtilityRoute) => void;
  /** Retained on the prop contract for caller compatibility. */
  onManageProjects?: () => void;
  onOpenShortcuts?: () => void;
};

type RowTint = 'blue' | 'purple' | 'amber' | 'green' | 'teal' | 'slate';

function SettingBadge({ modified }: { modified: boolean }) {
  if (!modified) return null;
  return <span className="setting-badge" data-badge="custom">已修改</span>;
}

function Setting({ id, title, description, icon, tint = 'slate', modified, stacked = false, children }: {
  id: string; title: string; description?: string; icon?: ReactNode; tint?: RowTint; modified?: boolean; stacked?: boolean; children: ReactNode;
}) {
  return <div className={`preference-row${stacked ? ' is-stacked' : ''}`} data-setting-id={id} tabIndex={-1}>
    <div className="preference-row-lead">
      {icon && <span className="pref-row-icon" data-tint={tint} aria-hidden="true">{icon}</span>}
      <div className="preference-label">
        <div className="preference-title-row">
          <h3 id={`preference-${id}`}>{title}</h3>
          {modified !== undefined && <SettingBadge modified={modified}/>}
        </div>
        {description && <p>{description}</p>}
      </div>
    </div>
    <div className="preference-control">{children}</div>
  </div>;
}

function splitShortcutKeycaps(formatted: string): string[] {
  if (formatted.includes(' + ')) {
    return formatted.split(' + ').filter(Boolean);
  }
  const caps: string[] = [];
  let rest = formatted;
  while (rest.length > 0 && /^[⇧⌘⌥⌃]/.test(rest)) {
    caps.push(rest[0]!);
    rest = rest.slice(1);
  }
  if (rest) caps.push(rest);
  return caps.length > 0 ? caps : [formatted];
}

function Choices<T extends string | number>({ label, value, items, disabled, onChange }: {
  label: string; value: T; items: { value: T; label: string; icon?: ReactNode }[]; disabled: boolean; onChange: (value: T) => void;
}) {
  return <div className="preference-choices" role="group" aria-label={label}>
    {items.map(item => (
      <button type="button" key={item.value} disabled={disabled} aria-pressed={value === item.value} onClick={() => onChange(item.value)}>
        {item.icon}{item.label}
      </button>
    ))}
  </div>;
}

const CLOSE_BEHAVIORS: { value: CloseBehavior; label: string }[] = [
  { value: 'ask', label: '每次询问' },
  { value: 'tray', label: '最小化到托盘' },
  { value: 'quit', label: '直接退出' },
];

const APPEARANCE_MODES: { value: Preferences['theme']; label: string; icon: typeof Monitor }[] = [
  { value: 'system', label: '跟随系统', icon: Monitor },
  { value: 'light', label: '浅色', icon: Sun },
  { value: 'dark', label: '深色', icon: Moon },
];

const THEME_PRESETS: { value: ThemePreset; label: string; lightNote?: string }[] = [
  { value: 'slate', label: '岩灰' },
  { value: 'paper', label: '暖纸' },
  { value: 'iris', label: '鸢尾' },
  { value: 'graphite', label: '深墨', lightNote: '深色推荐' },
];

function MiniWorkbenchArtwork() {
  return (
    <>
      <span className="theme-preset-rail">
        <span className="theme-preset-dots">
          <span className="theme-preset-dot is-close"/>
          <span className="theme-preset-dot is-min"/>
          <span className="theme-preset-dot is-max"/>
        </span>
        <span className="theme-preset-rail-item is-active"/>
        <span className="theme-preset-rail-item"/>
        <span className="theme-preset-rail-item is-short"/>
      </span>
      <span className="theme-preset-sheet">
        <span className="theme-preset-bar">
          <span className="theme-preset-bar-title"/>
          <span className="theme-preset-accent"/>
        </span>
        <span className="theme-preset-body">
          <span className="theme-preset-bubble"/>
          <span className="theme-preset-line"/>
          <span className="theme-preset-line is-short"/>
        </span>
        <span className="theme-preset-composer">
          <span className="theme-preset-composer-line"/>
          <span className="theme-preset-composer-send"/>
        </span>
      </span>
    </>
  );
}

const SURFACE_LIGHTS: { value: SurfaceLight; label: string }[] = [
  { value: 'off', label: '关闭' },
  { value: 'soft', label: '柔和' },
  { value: 'std', label: '明亮' },
];

const COMPOSER_SKINS: { value: ComposerSkin; label: string }[] = [
  { value: 'default', label: '默认' },
  { value: 'glass', label: '磨砂玻璃' },
  { value: 'prism', label: '棱镜微光' },
  { value: 'obsidian', label: '曜石质感' },
];

const ACTIVITY_TRAILS: { value: ActivityTrailMode; label: string }[] = [
  { value: 'off', label: '关闭' },
  { value: 'subtle', label: '轻柔脉动' },
  { value: 'beam', label: '边框流光' },
  { value: 'aurora', label: '底部极光' },
];

const SIDEBAR_BEAMS: { value: SidebarBeamMode; label: string }[] = [
  { value: 'off', label: '关闭' },
  { value: 'sweep', label: '底部扫光' },
  { value: 'pulse', label: '脉冲微光' },
];

const VISUAL_FX_PALETTES: { value: VisualFxPalette; label: string }[] = [
  { value: 'prism', label: '棱镜四色' },
  { value: 'aurora', label: '极光青紫' },
  { value: 'neon', label: '霓虹电光' },
  { value: 'accent', label: '跟随主题色' },
];

const DENSITIES: { value: DensityScale; label: string }[] = [
  { value: 'compact', label: '紧凑' },
  { value: 'comfortable', label: '舒适' },
  { value: 'cozy', label: '宽松' },
];

const CODE_FONTS: { value: CodeFontPreference; label: string }[] = [
  { value: 'default', label: '默认' },
  { value: 'cascadia', label: 'Cascadia' },
  { value: 'jetbrains', label: 'JetBrains' },
  { value: 'system', label: '系统等宽' },
];

const CODE_SIZES: { value: CodeFontSize; label: string }[] = [
  { value: 12, label: '12 px' },
  { value: 13, label: '13 px' },
  { value: 14, label: '14 px' },
  { value: 15, label: '15 px' },
];

const TOOL_DETAILS: { value: ToolDetailMode; label: string }[] = [
  { value: 'full', label: '完整过程' },
  { value: 'concise', label: '精简摘要' },
  { value: 'hidden', label: '仅正文' },
];

const NOTIFICATIONS: { id: NotificationCategory; label: string }[] = [
  { id: 'attention', label: '问题与审批' },
  { id: 'failures', label: '执行失败与异常' },
  { id: 'completion', label: '提交与完成' },
];

const SECTION_HEADINGS: Record<AppPreferencesSection, { title: string; subtitle?: string }> = {
  all: { title: '应用偏好' },
  general: { title: '常规与窗口', subtitle: '桌面窗口行为、后台通知与底部状态栏。' },
  appearance: { title: '外观与阅读', subtitle: '主题配色、界面密度、字体与对话过程细节。' },
  reading: { title: '阅读与对话', subtitle: '字体大小、阅读宽度、代码字体与对话过程细节。' },
  notifications: { title: '通知与提醒', subtitle: '系统通知权限、提示音与后台提醒类别。' },
  shortcuts: { title: '快捷键', subtitle: '搜索、设置、缩放与工作区常用操作。' },
  system: { title: '系统与数据', subtitle: '本地服务连接、应用更新、诊断、备份与本机存储位置。' },
};

export default function AppPreferences({
  disabled = false,
  section = 'all',
  system,
}: {
  disabled?: boolean;
  section?: AppPreferencesSection;
  system?: AppPreferencesSystemProps;
}) {
  const { preferences, persisted, update } = useAppPreferences();
  const desktop = useDesktopShellCapabilities();
  const isDesktop = useIsDesktopShell();
  const hasDesktopShell = desktop.available;
  const notify = useNotifyWhenAway();

  const showGeneral = section === 'all' || section === 'general';
  const showAppearance = section === 'all' || section === 'appearance';
  const showReading = section === 'all' || section === 'appearance' || section === 'reading';
  const showNotifications = showGeneral || section === 'notifications';
  const showShortcuts = section === 'all' || section === 'shortcuts';
  const showSystem = section === 'all' || section === 'system';

  const visualFxModified =
    preferences.composerSkin !== DEFAULT_PREFERENCES.composerSkin ||
    preferences.activityTrail !== DEFAULT_PREFERENCES.activityTrail ||
    preferences.sidebarBeam !== DEFAULT_PREFERENCES.sidebarBeam ||
    preferences.visualFxPalette !== DEFAULT_PREFERENCES.visualFxPalette ||
    preferences.effortSpectrum !== DEFAULT_PREFERENCES.effortSpectrum ||
    preferences.progressOrb !== DEFAULT_PREFERENCES.progressOrb;
  const appearanceModified =
    preferences.theme !== DEFAULT_PREFERENCES.theme ||
    preferences.themePreset !== DEFAULT_PREFERENCES.themePreset ||
    preferences.surfaceLight !== DEFAULT_PREFERENCES.surfaceLight ||
    preferences.uiZoom !== DEFAULT_PREFERENCES.uiZoom ||
    preferences.density !== DEFAULT_PREFERENCES.density ||
    preferences.reduceMotion !== DEFAULT_PREFERENCES.reduceMotion ||
    visualFxModified;
  const showVisualFxPalette =
    preferences.activityTrail !== 'off' ||
    preferences.sidebarBeam !== 'off' ||
    preferences.composerSkin === 'prism';
  const readingModified =
    preferences.fontSize !== DEFAULT_PREFERENCES.fontSize ||
    preferences.readingWidth !== DEFAULT_PREFERENCES.readingWidth ||
    preferences.codeFont !== DEFAULT_PREFERENCES.codeFont ||
    preferences.codeFontSize !== DEFAULT_PREFERENCES.codeFontSize ||
    preferences.toolDetail !== DEFAULT_PREFERENCES.toolDetail;
  const desktopModified =
    preferences.closeBehavior !== DEFAULT_PREFERENCES.closeBehavior ||
    preferences.alwaysOnTop !== DEFAULT_PREFERENCES.alwaysOnTop ||
    preferences.keepAwake !== DEFAULT_PREFERENCES.keepAwake;
  const notificationsModified = NOTIFICATIONS.some(item => preferences.notifications[item.id] !== DEFAULT_PREFERENCES.notifications[item.id]);
  const zoomPercent = Math.round(clampUiZoom(preferences.uiZoom) * 100);
  const heading = SECTION_HEADINGS[section];

  function restoreAppearance() {
    const {
      theme,
      themePreset,
      surfaceLight,
      density,
      reduceMotion,
      uiZoom,
      composerSkin,
      activityTrail,
      sidebarBeam,
      visualFxPalette,
      effortSpectrum,
      progressOrb,
    } = DEFAULT_PREFERENCES;
    update({
      theme,
      themePreset,
      surfaceLight,
      density,
      reduceMotion,
      uiZoom,
      composerSkin,
      activityTrail,
      sidebarBeam,
      visualFxPalette,
      effortSpectrum,
      progressOrb,
    });
  }
  function restoreVisualFx() {
    const { composerSkin, activityTrail, sidebarBeam, visualFxPalette, effortSpectrum, progressOrb } = DEFAULT_PREFERENCES;
    update({ composerSkin, activityTrail, sidebarBeam, visualFxPalette, effortSpectrum, progressOrb });
  }
  function restoreReading() {
    const { fontSize, readingWidth, codeFont, codeFontSize, toolDetail } = DEFAULT_PREFERENCES;
    update({ fontSize, readingWidth, codeFont, codeFontSize, toolDetail });
  }
  function restoreDesktop() {
    const { closeBehavior, alwaysOnTop, keepAwake } = DEFAULT_PREFERENCES;
    update({ closeBehavior, alwaysOnTop, keepAwake });
  }

  return <div className="app-preferences">
    <header className="preferences-heading">
      <div>
        <h2 id="preferences-title">{heading.title}</h2>
        {heading.subtitle && <p>{heading.subtitle}</p>}
      </div>
      {section !== 'shortcuts' && section !== 'system' && (
        <span className="preference-save-state" data-persisted={persisted ? 'true' : 'false'} role="status">
          {persisted && <Check size={12} aria-hidden="true"/>}
          <span>{persisted ? '自动保存' : '本窗口生效'}</span>
        </span>
      )}
    </header>
    {!persisted && section !== 'shortcuts' && section !== 'system' && <Notice compact tone="warning">无法保存偏好，重新打开页面后会恢复原设置。</Notice>}

    {showGeneral && (
      hasDesktopShell ? (
        <section className="preference-section" aria-labelledby="preferences-desktop-title" data-setting-id="desktop-window" tabIndex={-1}>
          <header>
            <h2 id="preferences-desktop-title"><AppWindow size={14} aria-hidden="true"/>桌面窗口</h2>
            <Button size="sm" variant="quiet" icon={<RotateCcw size={12}/>} disabled={disabled || !desktopModified} onClick={restoreDesktop}>恢复默认</Button>
          </header>
          <div className="preference-group">
            {desktop.tray && (
              <Setting
                id="close-behavior"
                title="关闭窗口时"
                description="控制点击窗口关闭按钮时的默认行为。"
                icon={<Power size={14} strokeWidth={1.75}/>}
                tint="blue"
                modified={preferences.closeBehavior !== DEFAULT_PREFERENCES.closeBehavior}
              >
                <Choices
                  label="关闭窗口时"
                  value={preferences.closeBehavior}
                  items={CLOSE_BEHAVIORS}
                  disabled={disabled}
                  onChange={closeBehavior => update({ closeBehavior })}
                />
              </Setting>
            )}
            {desktop.pin && (
              <Setting
                id="always-on-top"
                title="窗口置顶"
                description="保持 PrismLab 窗口显示在其他应用之上。"
                icon={<Pin size={14} strokeWidth={1.75}/>}
                tint="purple"
                modified={preferences.alwaysOnTop !== DEFAULT_PREFERENCES.alwaysOnTop}
              >
                <label className="preference-toggle">
                  <span>{preferences.alwaysOnTop ? '已开启' : '已关闭'}</span>
                  <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-always-on-top" checked={preferences.alwaysOnTop} disabled={disabled} onChange={event => update({ alwaysOnTop: event.target.checked })}/>
                </label>
              </Setting>
            )}
            {desktop.keepAwake && (
              <Setting
                id="keep-awake"
                title="防休眠"
                description="协作运行期间阻止系统自动空闲休眠。"
                icon={<Zap size={14} strokeWidth={1.75}/>}
                tint="amber"
                modified={preferences.keepAwake !== DEFAULT_PREFERENCES.keepAwake}
              >
                <Choices
                  label="防休眠"
                  value={preferences.keepAwake}
                  items={[{ value: 'off' as KeepAwakeMode, label: '关闭' }, { value: 'auto' as KeepAwakeMode, label: '运行中' }, { value: 'on' as KeepAwakeMode, label: '始终' }]}
                  disabled={disabled}
                  onChange={keepAwake => update({ keepAwake })}
                />
              </Setting>
            )}
          </div>
        </section>
      ) : (
        <section className="preference-section" aria-labelledby="preferences-desktop-title" data-setting-id="desktop-window" tabIndex={-1}>
          <header>
            <h2 id="preferences-desktop-title"><AppWindow size={14} aria-hidden="true"/>桌面窗口</h2>
          </header>
          <div className="preference-group">
            <div className="preference-row">
              <div className="preference-row-lead">
                <span className="pref-row-icon" data-tint="slate" aria-hidden="true"><Monitor size={14} strokeWidth={1.75}/></span>
                <div className="preference-label">
                  <h3>当前运行在浏览器模式</h3>
                  <p>关闭行为、窗口置顶与防休眠仅在桌面端应用可用。</p>
                </div>
              </div>
              <span className="setting-badge" data-badge="default">桌面端专属</span>
            </div>
          </div>
        </section>
      )
    )}

    {showNotifications && (
      <section className="preference-section" aria-labelledby="preferences-notifications-title" data-setting-id="notifications" tabIndex={-1}>
        <header>
          <h2 id="preferences-notifications-title"><Bell size={14} aria-hidden="true"/>通知与提示音</h2>
          <Button size="sm" variant="quiet" icon={<RotateCcw size={12}/>} disabled={disabled || (!notificationsModified && preferences.notifications.sound === DEFAULT_PREFERENCES.notifications.sound)} onClick={() => update({ notifications: { ...DEFAULT_PREFERENCES.notifications } })}>恢复默认</Button>
        </header>
        <div className="preference-group">
          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="amber" aria-hidden="true"><Bell size={14} strokeWidth={1.75}/></span>
              <div className="preference-label">
                <h3 id="preference-system-notifications">系统通知</h3>
                <p>通知权限由系统或浏览器管理。</p>
              </div>
            </div>
            <label className="preference-toggle">
              <span>{notify.pending ? '等待通知权限' : notify.enabled ? '已开启' : '已关闭'}</span>
              <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-system-notifications" checked={notify.enabled} disabled={disabled || !notify.supported || notify.pending} onChange={() => void notify.toggle()}/>
            </label>
          </div>
          {(!notify.supported || notify.refused || notify.error) && <p className="preference-notification-status" role="status">{notify.error || (!notify.supported ? '当前环境不支持系统通知。' : '通知权限已被拒绝，请在系统或浏览器中允许。')}</p>}
          <Setting id="notification-sound" title="后台提示音" icon={<Volume2 size={14} strokeWidth={1.75}/>} tint="purple" modified={preferences.notifications.sound !== DEFAULT_PREFERENCES.notifications.sound}>
            <div className="button-row">
              <Button size="sm" variant="quiet" icon={<Volume2 size={14} aria-hidden="true"/>} disabled={disabled} onClick={() => { playNotificationChime('attention', { force: true }); }}>试听</Button>
              <label className="preference-toggle">
                <span>{preferences.notifications.sound ? '已开启' : '已关闭'}</span>
                <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-notification-sound" checked={preferences.notifications.sound} disabled={disabled} onChange={event => update({ notifications: { ...preferences.notifications, sound: event.target.checked } })}/>
              </label>
            </div>
          </Setting>
          <fieldset className="notification-categories" disabled={disabled}>
            <legend><span>提醒内容</span><SettingBadge modified={notificationsModified}/></legend>
            {NOTIFICATIONS.map(item => (
              <label key={item.id}>
                <span><strong>{item.label}</strong></span>
                <input type="checkbox" className="switch" role="switch" checked={preferences.notifications[item.id]} onChange={event => update({ notifications: { ...preferences.notifications, [item.id]: event.target.checked } })}/>
              </label>
            ))}
          </fieldset>
        </div>
      </section>
    )}

    {showGeneral && (
      <section className="preference-section" aria-labelledby="preferences-workbench-bar-title">
        <header>
          <h2 id="preferences-workbench-bar-title"><PanelBottom size={14} aria-hidden="true"/>工作台栏位</h2>
        </header>
        <div className="preference-group">
          <Setting
            id="show-status-bar"
            title="底部状态栏"
            description="在窗口底部显示连接状态、Git 分支、活动任务与通知入口。"
            icon={<PanelBottom size={14} strokeWidth={1.75}/>}
            tint="teal"
            modified={preferences.showStatusBar !== DEFAULT_PREFERENCES.showStatusBar}
          >
            <label className="preference-toggle">
              <span>{preferences.showStatusBar ? '显示' : '隐藏'}</span>
              <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-show-status-bar" checked={preferences.showStatusBar} disabled={disabled} onChange={event => update({ showStatusBar: event.target.checked })}/>
            </label>
          </Setting>
        </div>
      </section>
    )}

    {showAppearance && <section className="preference-section" aria-labelledby="preferences-appearance-title">
      <header>
        <h2 id="preferences-appearance-title"><Palette size={14} aria-hidden="true"/>外观与显示</h2>
        <Button size="sm" variant="quiet" icon={<RotateCcw size={12}/>} disabled={disabled || !appearanceModified} onClick={restoreAppearance}>恢复默认</Button>
      </header>
      <div className="preference-group">
        <Setting
          id="appearance"
          title="外观模式"
          icon={<Monitor size={14} strokeWidth={1.75}/>}
          tint="blue"
          modified={preferences.theme !== DEFAULT_PREFERENCES.theme}
          stacked
        >
          <div className="appearance-mode-grid" role="group" aria-label="外观模式">
            {APPEARANCE_MODES.map(item => {
              const active = preferences.theme === item.value;
              const ModeIcon = item.icon;
              return (
                <button
                  key={item.value}
                  type="button"
                  className="theme-preset-card appearance-mode-card"
                  data-preview-preset={preferences.themePreset}
                  data-preview-mode={item.value}
                  aria-pressed={active}
                  disabled={disabled}
                  onClick={() => update({ theme: item.value })}
                >
                  {item.value === 'system' ? (
                    <span className="appearance-split-preview" aria-hidden="true">
                      <span className="theme-preset-preview appearance-split-layer appearance-split-light">
                        <MiniWorkbenchArtwork/>
                      </span>
                      <span className="theme-preset-preview appearance-split-layer appearance-split-dark">
                        <MiniWorkbenchArtwork/>
                      </span>
                      <span className="appearance-split-divider"/>
                    </span>
                  ) : (
                    <span className="theme-preset-preview" aria-hidden="true">
                      <MiniWorkbenchArtwork/>
                    </span>
                  )}
                  <span className="theme-preset-meta">
                    <span className="theme-preset-name-row">
                      <span className="appearance-mode-title">
                        <ModeIcon size={14} aria-hidden="true"/>
                        <strong>{item.label}</strong>
                      </span>
                      {active && <span className="theme-preset-check" aria-hidden="true"><Check size={12}/></span>}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        </Setting>

        <Setting
          id="theme-preset"
          title="配色预设"
          icon={<Palette size={14} strokeWidth={1.75}/>}
          tint="purple"
          modified={preferences.themePreset !== DEFAULT_PREFERENCES.themePreset}
          stacked
        >
          <div className="theme-preset-grid" role="group" aria-label="配色预设">
            {THEME_PRESETS.map(item => {
              const active = preferences.themePreset === item.value;
              return (
                <button
                  key={item.value}
                  type="button"
                  className="theme-preset-card"
                  data-preview-preset={item.value}
                  aria-pressed={active}
                  disabled={disabled}
                  onClick={() => update({ themePreset: item.value })}
                >
                  <span className="theme-preset-preview" aria-hidden="true">
                    <MiniWorkbenchArtwork/>
                  </span>
                  <span className="theme-preset-meta">
                    <span className="theme-preset-name-row">
                      <span className="theme-preset-label-group">
                        <span className="theme-preset-swatch" data-swatch-preset={item.value} aria-hidden="true">
                          <span className="theme-preset-swatch-base"/>
                          <span className="theme-preset-swatch-accent"/>
                        </span>
                        <strong>{item.label}</strong>
                        {item.lightNote && <span className="theme-preset-tag">{item.lightNote}</span>}
                      </span>
                      {active && <span className="theme-preset-check" aria-hidden="true"><Check size={12}/></span>}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        </Setting>

        <Setting
          id="surface-light"
          title="表面光照"
          icon={<Sparkles size={14} strokeWidth={1.75}/>}
          tint="amber"
          modified={preferences.surfaceLight !== DEFAULT_PREFERENCES.surfaceLight}
        >
          <Choices label="表面光照" value={preferences.surfaceLight} items={SURFACE_LIGHTS} disabled={disabled} onChange={surfaceLight => update({ surfaceLight })}/>
        </Setting>

        <Setting
          id="ui-zoom"
          title="界面缩放"
          description={`${shortcutLabel('zoomOut')} / ${shortcutLabel('zoomIn')} / ${shortcutLabel('zoomReset')}`}
          icon={<ZoomIn size={14} strokeWidth={1.75}/>}
          tint="teal"
          modified={preferences.uiZoom !== DEFAULT_PREFERENCES.uiZoom}
        >
          <div className="button-row" role="group" aria-label="界面缩放">
            <Button size="sm" variant="secondary" aria-label="缩小界面" disabled={disabled || preferences.uiZoom <= UI_ZOOM_MIN} onClick={() => update({ uiZoom: clampUiZoom(preferences.uiZoom - UI_ZOOM_STEP) })}>−</Button>
            <span className="subtle-label tabular-nums" aria-live="polite">{zoomPercent}%</span>
            <Button size="sm" variant="secondary" aria-label="放大界面" disabled={disabled || preferences.uiZoom >= UI_ZOOM_MAX} onClick={() => update({ uiZoom: clampUiZoom(preferences.uiZoom + UI_ZOOM_STEP) })}>+</Button>
            <Button size="sm" variant="quiet" disabled={disabled || preferences.uiZoom === DEFAULT_PREFERENCES.uiZoom} onClick={() => update({ uiZoom: DEFAULT_PREFERENCES.uiZoom })}>重置</Button>
          </div>
        </Setting>

        <Setting
          id="density"
          title="界面密度"
          icon={<LayoutGrid size={14} strokeWidth={1.75}/>}
          tint="blue"
          modified={preferences.density !== DEFAULT_PREFERENCES.density}
        >
          <Choices label="界面密度" value={preferences.density} items={DENSITIES} disabled={disabled} onChange={density => update({ density })}/>
        </Setting>

        <Setting
          id="motion"
          title="减少动态效果"
          icon={<Eye size={14} strokeWidth={1.75}/>}
          tint="green"
          modified={preferences.reduceMotion !== DEFAULT_PREFERENCES.reduceMotion}
        >
          <label className="preference-toggle">
            <span>{preferences.reduceMotion ? '已开启' : '跟随系统'}</span>
            <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-motion" checked={preferences.reduceMotion} disabled={disabled} onChange={event => update({ reduceMotion: event.target.checked })}/>
          </label>
        </Setting>
      </div>
    </section>}

    {showAppearance && <section className="preference-section" aria-labelledby="preferences-visual-fx-title">
      <header>
        <h2 id="preferences-visual-fx-title"><Wand2 size={14} aria-hidden="true"/>视觉与动效</h2>
        <Button size="sm" variant="quiet" icon={<RotateCcw size={12}/>} disabled={disabled || !visualFxModified} onClick={restoreVisualFx}>恢复默认</Button>
      </header>
      <div className="preference-group">
        <Setting
          id="composer-skin"
          title="输入框皮肤"
          description="调整主对话输入框的质感与材质层次。"
          icon={<Wand2 size={14} strokeWidth={1.75}/>}
          tint="purple"
          modified={preferences.composerSkin !== DEFAULT_PREFERENCES.composerSkin}
        >
          <Choices label="输入框皮肤" value={preferences.composerSkin} items={COMPOSER_SKINS} disabled={disabled} onChange={composerSkin => update({ composerSkin })}/>
        </Setting>

        <Setting
          id="activity-trail"
          title="工作活跃轨迹"
          description="Agent 运行期间在工作区周围呈现动态状态轨迹。"
          icon={<Sparkles size={14} strokeWidth={1.75}/>}
          tint="blue"
          modified={preferences.activityTrail !== DEFAULT_PREFERENCES.activityTrail}
        >
          <Choices label="工作活跃轨迹" value={preferences.activityTrail} items={ACTIVITY_TRAILS} disabled={disabled} onChange={activityTrail => update({ activityTrail })}/>
        </Setting>

        <Setting
          id="sidebar-beam"
          title="侧栏运行流光"
          description="在左侧栏标记正在推进中的对话与后台运行。"
          icon={<PanelLeft size={14} strokeWidth={1.75}/>}
          tint="teal"
          modified={preferences.sidebarBeam !== DEFAULT_PREFERENCES.sidebarBeam}
        >
          <Choices label="侧栏运行流光" value={preferences.sidebarBeam} items={SIDEBAR_BEAMS} disabled={disabled} onChange={sidebarBeam => update({ sidebarBeam })}/>
        </Setting>

        {showVisualFxPalette && (
          <Setting
            id="visual-fx-palette"
            title="流光色板"
            description="为工作活跃轨迹、侧栏流光与棱镜微光选择配色方案。"
            icon={<Palette size={14} strokeWidth={1.75}/>}
            tint="amber"
            modified={preferences.visualFxPalette !== DEFAULT_PREFERENCES.visualFxPalette}
          >
            <Choices label="流光色板" value={preferences.visualFxPalette} items={VISUAL_FX_PALETTES} disabled={disabled} onChange={visualFxPalette => update({ visualFxPalette })}/>
          </Setting>
        )}

        <Setting
          id="effort-spectrum"
          title="思考深度光谱渐变"
          description="按思考深度档位（low → max / ultra）显示渐变色阶。"
          icon={<Gauge size={14} strokeWidth={1.75}/>}
          tint="green"
          modified={preferences.effortSpectrum !== DEFAULT_PREFERENCES.effortSpectrum}
        >
          <label className="preference-toggle">
            <span>{preferences.effortSpectrum ? '已开启' : '已关闭'}</span>
            <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-effort-spectrum" checked={preferences.effortSpectrum} disabled={disabled} onChange={event => update({ effortSpectrum: event.target.checked })}/>
          </label>
        </Setting>

        <Setting
          id="progress-orb"
          title="3D 任务粒子球"
          description="在任务推进视图中以 3D 粒子球直观呈现多 Agent 执行进度。"
          icon={<Orbit size={14} strokeWidth={1.75}/>}
          tint="blue"
          modified={preferences.progressOrb !== DEFAULT_PREFERENCES.progressOrb}
        >
          <label className="preference-toggle">
            <span>{preferences.progressOrb ? '已开启' : '已关闭'}</span>
            <input type="checkbox" className="switch" role="switch" aria-labelledby="preference-progress-orb" checked={preferences.progressOrb} disabled={disabled} onChange={event => update({ progressOrb: event.target.checked })}/>
          </label>
        </Setting>
      </div>
    </section>}

    {showReading && <section className="preference-section" aria-labelledby="preferences-reading-title">
      <header>
        <h2 id="preferences-reading-title"><BookOpen size={14} aria-hidden="true"/>阅读与对话</h2>
        <Button size="sm" variant="quiet" icon={<RotateCcw size={12}/>} disabled={disabled || !readingModified} onClick={restoreReading}>恢复默认</Button>
      </header>
      <div className="preference-group">
        <Setting id="font-size" title="正文大小" icon={<Type size={14} strokeWidth={1.75}/>} tint="blue" modified={preferences.fontSize !== DEFAULT_PREFERENCES.fontSize}>
          <Choices label="正文大小" value={preferences.fontSize} items={[14, 16, 18, 20].map(value => ({ value: value as Preferences['fontSize'], label: `${value} px` }))} disabled={disabled} onChange={fontSize => update({ fontSize })}/>
        </Setting>

        <Setting id="reading-width" title="阅读宽度" icon={<Columns2 size={14} strokeWidth={1.75}/>} tint="teal" modified={preferences.readingWidth !== DEFAULT_PREFERENCES.readingWidth}>
          <Choices label="阅读宽度" value={preferences.readingWidth} items={[{ value: 'standard', label: '标准' }, { value: 'wide', label: '宽' }, { value: 'full', label: '全宽' }]} disabled={disabled} onChange={readingWidth => update({ readingWidth })}/>
        </Setting>

        <Setting id="code-font" title="代码字体" icon={<Code2 size={14} strokeWidth={1.75}/>} tint="purple" modified={preferences.codeFont !== DEFAULT_PREFERENCES.codeFont}>
          <Choices label="代码字体" value={preferences.codeFont} items={CODE_FONTS} disabled={disabled} onChange={codeFont => update({ codeFont })}/>
        </Setting>

        <Setting id="code-size" title="代码字号" icon={<Type size={14} strokeWidth={1.75}/>} tint="slate" modified={preferences.codeFontSize !== DEFAULT_PREFERENCES.codeFontSize}>
          <Choices label="代码字号" value={preferences.codeFontSize} items={CODE_SIZES} disabled={disabled} onChange={codeFontSize => update({ codeFontSize })}/>
        </Setting>

        <Setting id="tool-detail" title="对话过程细节" description="错误、审批与提问始终显示。" icon={<Layers size={14} strokeWidth={1.75}/>} tint="amber" modified={preferences.toolDetail !== DEFAULT_PREFERENCES.toolDetail}>
          <Choices label="对话过程细节" value={preferences.toolDetail} items={TOOL_DETAILS} disabled={disabled} onChange={toolDetail => update({ toolDetail })}/>
        </Setting>
      </div>
      <div className="reading-preview" aria-label="阅读效果预览">
        <span>预览</span>
        <div className="reading-preview-body">
          <strong>让研究过程更容易阅读</strong>
          <p>主对话保留目标、分工和结论，右侧栏呈现当前任务与资料。你可以按阅读习惯调整文字、间距、代码字体和宽度。</p>
          <pre className="reading-preview-code"><code>const metrics = evaluateRun(submission, &#123; strict: true &#125;); // 核对实验结果</code></pre>
        </div>
      </div>
    </section>}

    {showShortcuts && <section className="preference-section" aria-labelledby="preferences-title" data-setting-id="shortcuts" tabIndex={-1}>
      {system?.onOpenShortcuts && (
        <header>
          <Button size="sm" variant="secondary" disabled={disabled} onClick={system.onOpenShortcuts}>快捷键一览</Button>
        </header>
      )}
      <div className="preference-group">
        <dl className="preference-shortcuts">
          {SHORTCUTS.map(item => {
            const label = shortcutLabel(item.id);
            const keycaps = splitShortcutKeycaps(label);
            return (
              <div key={item.id}>
                <dt>{item.label}</dt>
                <dd className="preference-shortcut-keys" aria-label={label}>
                  {keycaps.map((cap, index) => (
                    <kbd key={`${item.id}-${index}`}>{cap}</kbd>
                  ))}
                </dd>
              </div>
            );
          })}
        </dl>
      </div>
    </section>}

    {showSystem && (
      <section className="preference-section" aria-labelledby="preferences-service-title" data-setting-id="lab-service" tabIndex={-1}>
        <header>
          <h2 id="preferences-service-title"><Server size={14} aria-hidden="true"/>本地服务与诊断</h2>
        </header>
        <div className="preference-group">
          <div className="preference-row">
            <div className="preference-row-lead">
              <span className="pref-row-icon" data-tint="green" aria-hidden="true"><Activity size={14} strokeWidth={1.75}/></span>
              <div className="preference-label">
                <h3>连接状态</h3>
              </div>
            </div>
            <div className="preference-control button-row">
              {system?.connectionStatus && <ConnectionState connection={system.connectionStatus} active={system.active ?? true}/>}
              {system?.onRefresh && (
                <Button
                  size="sm"
                  variant="secondary"
                  icon={<RefreshCw size={14} className={system.refreshing ? 'spin' : undefined}/>}
                  disabled={disabled || !(system.active ?? true) || system.refreshing}
                  onClick={system.onRefresh}
                >
                  刷新状态
                </Button>
              )}
            </div>
          </div>

          <AppUpdateSettingsRow
            api={system?.api}
            connected={
              system?.connectionStatus !== undefined
                ? system.connectionStatus === 'connected' && (system.active ?? true)
                : undefined
            }
            disabled={disabled}
          />

          {system?.hasActiveProject && system?.onExportDiagnostics && (
            <div className="preference-row" data-setting-id="lab-diagnostics" tabIndex={-1}>
              <div className="preference-row-lead">
                <span className="pref-row-icon" data-tint="blue" aria-hidden="true"><Download size={14} strokeWidth={1.75}/></span>
                <div className="preference-label">
                  <h3>脱敏诊断包</h3>
                  <p>不包含密钥或凭据。</p>
                </div>
              </div>
              <div className="preference-control">
                <Button
                  size="sm"
                  variant="secondary"
                  icon={<Download size={14}/>}
                  disabled={disabled || system.connectionStatus !== 'connected' || system.diagnosticBusy}
                  onClick={system.onExportDiagnostics}
                >
                  {system.diagnosticBusy ? '正在导出…' : '导出脱敏诊断'}
                </Button>
              </div>
            </div>
          )}

          {!isDesktop && (
            <div className="preference-row" data-setting-id="lab-exit" tabIndex={-1}>
              <div className="preference-row-lead">
                <span className="pref-row-icon" data-tint="amber" aria-hidden="true"><LogOut size={14} strokeWidth={1.75}/></span>
                <div className="preference-label">
                  <h3>退出 Lab</h3>
                  <p>离开当前页面或停止本地后台服务。</p>
                </div>
              </div>
              <div className="preference-control settings-exit-control">
                <LabExitButton/>
              </div>
            </div>
          )}
        </div>
      </section>
    )}
  </div>;
}
