import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react';
import {
  AlertCircle,
  ArrowUpRight,
  Check,
  ChevronDown,
  Loader2,
  Plug,
  Search,
  X,
} from 'lucide-react';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import type { AgentModelsView } from '../settings/types';

export interface SearchableModelPickerProps {
  runtime: string;
  agentName: string;
  value: string;
  modelsView: AgentModelsView | null;
  loading: boolean;
  loadError?: string;
  disabled?: boolean;
  allowAutoDefault?: boolean;
  ariaLabel?: string;
  onChange: (modelId: string) => void;
  onRetryLoad?: () => void;
  onOpenAgentConfig?: (runtime: string) => void;
  onOpenChannels?: () => void;
}

export interface ConfiguredModelOption {
  id: string;
  label: string;
  source: string;
  sourceLabel: string;
  detail: string;
  isDefault: boolean;
}

type PickerEntry =
  | {
      kind: 'auto';
      value: '';
      modelId: string;
      label: string;
      subtext: string;
      sourceLabel: string;
    }
  | { kind: 'model'; value: string; option: ConfiguredModelOption };

function formatModelSourceLabel(source?: string | null, detail?: string | null): string {
  const normalized = (source ?? '').trim().toLowerCase();
  if (normalized === 'channel') return 'API 渠道';
  if (normalized === 'native_config') {
    if (detail && /渠道|channel/i.test(detail)) return 'API 渠道';
    return '本机配置';
  }
  if (normalized === 'default_only') return '本机默认';
  if (
    normalized === 'native_alias' ||
    normalized === 'native_cache' ||
    normalized === 'native_session'
  ) {
    return '原生发现';
  }
  return '已配置';
}

export function extractConfiguredModels(modelsView: AgentModelsView | null): {
  defaultModel: string;
  options: ConfiguredModelOption[];
} {
  if (!modelsView) {
    return { defaultModel: '', options: [] };
  }
  const defaultModel = modelsView.default_model?.trim() ?? '';
  const byId = new Map<string, ConfiguredModelOption>();

  for (const item of modelsView.items ?? []) {
    const id = item.id?.trim();
    if (!id || byId.has(id)) continue;
    const rawLabel = item.label?.trim();
    const detail = item.detail?.trim() ?? '';
    byId.set(id, {
      id,
      label: rawLabel || id,
      source: item.source ?? 'native_config',
      sourceLabel: formatModelSourceLabel(item.source, detail),
      detail,
      isDefault: defaultModel !== '' && id === defaultModel,
    });
  }

  if (defaultModel && !byId.has(defaultModel)) {
    byId.set(defaultModel, {
      id: defaultModel,
      label: defaultModel,
      source: 'default_only',
      sourceLabel: '本机默认',
      detail: 'Agent 当前默认配置',
      isDefault: true,
    });
  }

  const options = [...byId.values()];
  // Keep default model easily discoverable near the top without breaking explicit ordering of the rest.
  if (defaultModel) {
    options.sort((a, b) => Number(b.isDefault) - Number(a.isDefault));
  }

  return { defaultModel, options };
}

export function resolveConcreteDefaultModel(modelsView: AgentModelsView | null): string | null {
  const { defaultModel, options } = extractConfiguredModels(modelsView);
  if (defaultModel) return defaultModel;
  return options[0]?.id ?? null;
}

export function SearchableModelPicker({
  runtime,
  agentName,
  value,
  modelsView,
  loading,
  loadError,
  disabled = false,
  allowAutoDefault = true,
  ariaLabel,
  onChange,
  onRetryLoad,
  onOpenAgentConfig,
  onOpenChannels,
}: SearchableModelPickerProps) {
  const listboxId = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);

  const [open, setOpen] = useState(false);
  const [openUpward, setOpenUpward] = useState(false);
  const [search, setSearch] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);

  const trimmedValue = value.trim();
  const isLoaded = modelsView !== null;

  const { defaultModel, options } = useMemo(
    () => extractConfiguredModels(modelsView),
    [modelsView],
  );

  const isUnconfigured = isLoaded && options.length === 0 && !defaultModel;
  const hasConfigRoute = Boolean(onOpenAgentConfig || onOpenChannels);

  const handleOpenConfig = useCallback(() => {
    setOpen(false);
    if (onOpenAgentConfig) {
      onOpenAgentConfig(runtime);
    } else if (onOpenChannels) {
      onOpenChannels();
    }
  }, [onOpenAgentConfig, onOpenChannels, runtime]);

  const effectiveDefaultOption = useMemo<ConfiguredModelOption | null>(() => {
    if (options.length === 0) return null;
    if (defaultModel) {
      return options.find(option => option.id === defaultModel) ?? options[0];
    }
    return options[0];
  }, [defaultModel, options]);

  const selectedOption = useMemo(
    () => (trimmedValue ? options.find(option => option.id === trimmedValue) ?? null : null),
    [options, trimmedValue],
  );
  const hasLegacySavedValue = Boolean(trimmedValue && isLoaded && !selectedOption);

  const filteredOptions = useMemo(() => {
    const needle = search.trim().toLocaleLowerCase();
    if (!needle) return options;
    return options.filter(option =>
      `${option.id} ${option.label} ${option.detail} ${option.source} ${option.sourceLabel}`
        .toLocaleLowerCase()
        .includes(needle),
    );
  }, [options, search]);

  const showAutoEntry = useMemo(() => {
    if (!allowAutoDefault || !effectiveDefaultOption) return false;
    const needle = search.trim().toLocaleLowerCase();
    if (!needle) return true;
    return `跟随默认 ${effectiveDefaultOption.id} ${effectiveDefaultOption.label} ${effectiveDefaultOption.sourceLabel}`
      .toLocaleLowerCase()
      .includes(needle);
  }, [allowAutoDefault, effectiveDefaultOption, search]);

  const entries = useMemo<PickerEntry[]>(() => {
    const list: PickerEntry[] = [];
    if (showAutoEntry && effectiveDefaultOption) {
      list.push({
        kind: 'auto',
        value: '',
        modelId: effectiveDefaultOption.id,
        label: `跟随默认 · ${effectiveDefaultOption.id}`,
        subtext: `沿用 ${agentName} 当前默认配置`,
        sourceLabel: effectiveDefaultOption.sourceLabel,
      });
    }
    for (const option of filteredOptions) {
      list.push({ kind: 'model', value: option.id, option });
    }
    return list;
  }, [agentName, effectiveDefaultOption, filteredOptions, showAutoEntry]);

  // Reset highlighted row whenever filtered list changes.
  useEffect(() => {
    if (!open) return;
    const currentIndex = entries.findIndex(entry => entry.value === trimmedValue);
    setActiveIndex(currentIndex >= 0 ? currentIndex : 0);
  }, [entries, open, trimmedValue]);

  // Close when switching runtime or becoming disabled/unconfigured.
  useEffect(() => {
    setOpen(false);
    setSearch('');
  }, [runtime]);

  useEffect(() => {
    if (disabled || isUnconfigured) setOpen(false);
  }, [disabled, isUnconfigured]);

  // Focus search box when opened, and handle click-outside + Escape.
  useEffect(() => {
    if (!open) return;
    const rafId = window.requestAnimationFrame(() => {
      searchInputRef.current?.focus();
    });
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (target && rootRef.current && !rootRef.current.contains(target)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.cancelAnimationFrame(rafId);
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  const togglePopover = useCallback(() => {
    if (disabled) return;
    if (open) {
      setOpen(false);
      return;
    }
    if (rootRef.current) {
      const rect = rootRef.current.getBoundingClientRect();
      const spaceBelow = window.innerHeight - rect.bottom;
      setOpenUpward(spaceBelow < 310 && rect.top > 260);
    }
    setSearch('');
    setOpen(true);
  }, [disabled, open]);

  const selectValue = useCallback(
    (nextValue: string) => {
      onChange(nextValue);
      setOpen(false);
      setSearch('');
      triggerRef.current?.focus();
    },
    [onChange],
  );

  const handleSearchKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setActiveIndex(current => (entries.length ? (current + 1) % entries.length : 0));
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        setActiveIndex(current =>
          entries.length ? (current - 1 + entries.length) % entries.length : 0,
        );
      } else if (event.key === 'Enter') {
        event.preventDefault();
        const chosen = entries[activeIndex];
        if (chosen) selectValue(chosen.value);
      } else if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    },
    [activeIndex, entries, selectValue],
  );

  // 1. Loading before any modelsView arrived
  if (loading && !isLoaded) {
    return (
      <div className="model-picker-state is-loading" aria-busy="true">
        <Loader2 size={13} strokeWidth={1.75} className="spin" aria-hidden="true" />
        <span className="model-picker-state-text">
          {trimmedValue ? (
            <>
              <code className="teams-mono">{trimmedValue}</code>
              <span>· 正在读取已配置模型…</span>
            </>
          ) : (
            '正在读取已配置模型…'
          )}
        </span>
      </div>
    );
  }

  // 2. Load error with no cached modelsView
  if (loadError && !isLoaded) {
    return (
      <div className="model-picker-state is-error" title={loadError}>
        <span className="model-picker-state-leading">
          <AlertCircle size={13} strokeWidth={1.75} aria-hidden="true" />
          <span className="model-picker-state-text">
            {trimmedValue ? (
              <>
                已保存 <code className="teams-mono">{trimmedValue}</code> · 读取失败
              </>
            ) : (
              '未能读取模型列表'
            )}
          </span>
        </span>
        <span className="model-picker-state-actions">
          {onRetryLoad && (
            <button
              type="button"
              className="model-picker-inline-btn"
              disabled={disabled}
              onClick={onRetryLoad}
            >
              重试
            </button>
          )}
          {hasConfigRoute && (
            <button
              type="button"
              className="model-picker-config-btn"
              disabled={disabled}
              onClick={handleOpenConfig}
            >
              <span>前往配置</span>
              <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
        </span>
      </div>
    );
  }

  // 3. Loaded with 0 configured models and no default_model — truthful unconfigured state
  if (isUnconfigured) {
    if (trimmedValue) {
      return (
        <div className="model-picker-unconfigured is-legacy-only">
          <div className="model-picker-unconfigured-row">
            <span className="model-picker-state-leading">
              <Plug size={13} strokeWidth={1.75} aria-hidden="true" />
              <span className="model-picker-state-text">
                已保存: <code className="teams-mono">{trimmedValue}</code>
                <span className="model-picker-muted-note">（当前未在已配置列表中）</span>
              </span>
            </span>
          </div>
          <div className="model-picker-unconfigured-actions">
            <button
              type="button"
              className="model-picker-inline-btn"
              disabled={disabled}
              onClick={() => onChange('')}
            >
              清除
            </button>
            {hasConfigRoute && (
              <button
                type="button"
                className="model-picker-config-btn"
                disabled={disabled}
                onClick={handleOpenConfig}
              >
                <span>前往配置模型</span>
                <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
              </button>
            )}
          </div>
        </div>
      );
    }

    return (
      <div className="model-picker-unconfigured">
        <span className="model-picker-state-leading">
          <Plug size={13} strokeWidth={1.75} aria-hidden="true" />
          <span className="model-picker-state-text">尚未配置可用模型</span>
        </span>
        {hasConfigRoute ? (
          <button
            type="button"
            className="model-picker-config-btn"
            disabled={disabled}
            onClick={handleOpenConfig}
          >
            <span>前往配置模型</span>
            <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
          </button>
        ) : (
          <span className="model-picker-muted-note">需先配置 API 渠道或本机模型</span>
        )}
      </div>
    );
  }

  // 4. Not yet fetched (e.g. offline or deferred)
  if (!isLoaded) {
    return (
      <div className="model-picker-state is-idle">
        <span className="model-picker-state-leading">
          <ModelBrandIcon
            model={trimmedValue || defaultModel || null}
            size={14}
            className="model-picker-trigger-icon"
          />
          <span className="model-picker-state-text">
            {trimmedValue ? (
              <code className="teams-mono">{trimmedValue}</code>
            ) : (
              '尚未读取模型列表'
            )}
          </span>
        </span>
        <span className="model-picker-state-actions">
          {onRetryLoad && (
            <button
              type="button"
              className="model-picker-inline-btn"
              disabled={disabled}
              onClick={onRetryLoad}
            >
              读取模型
            </button>
          )}
          {hasConfigRoute && (
            <button
              type="button"
              className="model-picker-config-btn"
              disabled={disabled}
              onClick={handleOpenConfig}
            >
              <span>前往配置</span>
              <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
        </span>
      </div>
    );
  }

  // 5. Configured models exist — full searchable combobox!
  const selectedModelId = trimmedValue || null;
  const defaultModelId = effectiveDefaultOption?.id ?? (defaultModel || null);

  const triggerDisplayLabel =
    trimmedValue === ''
      ? effectiveDefaultOption?.label ?? effectiveDefaultOption?.id ?? ''
      : selectedOption
        ? selectedOption.label
        : trimmedValue;

  const triggerSourceLabel =
    trimmedValue === ''
      ? effectiveDefaultOption?.sourceLabel ?? ''
      : selectedOption?.sourceLabel ?? '';

  return (
    <div
      ref={rootRef}
      className="model-picker"
      data-open={open ? 'true' : undefined}
    >
      <button
        ref={triggerRef}
        type="button"
        className="model-picker-trigger"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-label={ariaLabel ?? `${agentName} 模型`}
        disabled={disabled}
        onClick={togglePopover}
      >
        <ModelBrandIcon
          model={selectedModelId || defaultModelId}
          size={14}
          className="model-picker-trigger-icon"
        />
        <span className="model-picker-trigger-main">
          <span className="model-picker-trigger-name teams-mono">{triggerDisplayLabel}</span>
          {trimmedValue === '' && (
            <span className="model-picker-micro-tag is-default">默认</span>
          )}
          {hasLegacySavedValue && (
            <span className="model-picker-micro-tag is-legacy">未在列表</span>
          )}
          {triggerSourceLabel && !hasLegacySavedValue && (
            <span className="model-picker-micro-tag is-source">{triggerSourceLabel}</span>
          )}
        </span>
        <ChevronDown
          size={14}
          strokeWidth={1.75}
          className="model-picker-chevron"
          aria-hidden="true"
        />
      </button>

      {open && (
        <div
          className="model-picker-popover"
          data-placement={openUpward ? 'top' : 'bottom'}
        >
          <div className="model-picker-search-bar">
            <div className="model-picker-search-field">
              <Search
                size={13}
                strokeWidth={1.75}
                className="model-picker-search-icon"
                aria-hidden="true"
              />
              <input
                ref={searchInputRef}
                type="text"
                className="model-picker-search-input"
                value={search}
                placeholder="搜索已配置模型…"
                aria-label={`搜索 ${agentName} 已配置模型`}
                onChange={event => setSearch(event.target.value)}
                onKeyDown={handleSearchKeyDown}
              />
              {search && (
                <button
                  type="button"
                  className="model-picker-search-clear"
                  aria-label="清空模型搜索"
                  onClick={() => {
                    setSearch('');
                    searchInputRef.current?.focus();
                  }}
                >
                  <X size={12} strokeWidth={1.75} aria-hidden="true" />
                </button>
              )}
            </div>
          </div>

          {hasLegacySavedValue && (
            <div className="model-picker-legacy-banner">
              <span className="model-picker-legacy-copy">
                已保存: <code className="teams-mono">{trimmedValue}</code>（当前未在已配置列表中）
              </span>
              <button
                type="button"
                className="model-picker-inline-btn"
                onClick={() => selectValue('')}
              >
                清除
              </button>
            </div>
          )}

          <div
            id={listboxId}
            className="model-picker-list"
            role="listbox"
            aria-label={`${agentName} 已配置模型`}
          >
            {entries.length === 0 ? (
              <div className="model-picker-empty">
                <span>没有匹配「{search.trim()}」的已配置模型</span>
                {search && (
                  <button
                    type="button"
                    className="model-picker-inline-btn"
                    onClick={() => {
                      setSearch('');
                      searchInputRef.current?.focus();
                    }}
                  >
                    清空搜索
                  </button>
                )}
              </div>
            ) : (
              entries.map((entry, index) => {
                const isSelected = entry.value === trimmedValue;
                const isHighlighted = index === activeIndex;
                if (entry.kind === 'auto') {
                  return (
                    <div key="__auto_default__" className="model-picker-default-group">
                      <button
                        type="button"
                        role="option"
                        className="model-picker-option is-auto"
                        aria-selected={isSelected}
                        data-highlighted={isHighlighted ? 'true' : undefined}
                        onMouseEnter={() => setActiveIndex(index)}
                        onClick={() => selectValue('')}
                      >
                        <span className="model-picker-option-icon" aria-hidden="true">
                          <ModelBrandIcon model={entry.modelId} size={14} />
                        </span>
                        <span className="model-picker-option-body">
                          <span className="model-picker-option-top">
                            <span className="model-picker-option-title">{entry.label}</span>
                            <span className="model-picker-micro-tag is-source">
                              {entry.sourceLabel}
                            </span>
                          </span>
                          <span className="model-picker-option-sub">{entry.subtext}</span>
                        </span>
                        <span className="model-picker-option-check" aria-hidden="true">
                          {isSelected && <Check size={14} strokeWidth={2} />}
                        </span>
                      </button>
                    </div>
                  );
                }

                const { option } = entry;
                const showDistinctId = option.label !== option.id;
                return (
                  <button
                    key={option.id}
                    type="button"
                    role="option"
                    className="model-picker-option"
                    aria-selected={isSelected}
                    data-highlighted={isHighlighted ? 'true' : undefined}
                    onMouseEnter={() => setActiveIndex(index)}
                    onClick={() => selectValue(option.id)}
                  >
                    <span className="model-picker-option-icon" aria-hidden="true">
                      <ModelBrandIcon model={option.id} size={14} />
                    </span>
                    <span className="model-picker-option-body">
                      <span className="model-picker-option-top">
                        <span className="model-picker-option-title">{option.label}</span>
                        <span className="model-picker-micro-tag is-source">
                          {option.sourceLabel}
                        </span>
                        {option.isDefault && (
                          <span className="model-picker-micro-tag is-default">默认</span>
                        )}
                      </span>
                      {(showDistinctId || option.detail) && (
                        <span className="model-picker-option-sub">
                          {showDistinctId && (
                            <code className="teams-mono model-picker-option-id">{option.id}</code>
                          )}
                          {option.detail && (
                            <span className="model-picker-option-detail">{option.detail}</span>
                          )}
                        </span>
                      )}
                    </span>
                    <span className="model-picker-option-check" aria-hidden="true">
                      {isSelected && <Check size={14} strokeWidth={2} />}
                    </span>
                  </button>
                );
              })
            )}
          </div>

          <div className="model-picker-footer">
            <span className="model-picker-footer-count tabular-nums">
              {search.trim()
                ? `${filteredOptions.length} / ${options.length} 个模型`
                : `共 ${options.length} 个已配置模型`}
            </span>
            {hasConfigRoute && (
              <button
                type="button"
                className="model-picker-footer-link"
                onClick={handleOpenConfig}
              >
                <span>管理此 Agent 模型与渠道</span>
                <ArrowUpRight size={12} strokeWidth={1.75} aria-hidden="true" />
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export default SearchableModelPicker;
