import { Workflow } from 'lucide-react';
import { FastBolt } from './EffortGlyph';
import type { NativeModelControls } from './nativeModels';
import {
  effectiveFastMode,
  effectiveServiceTier,
  effectiveUltracode,
  hasRuntimeControls,
  serviceTierDisplayLabel,
  serviceTierSpeedKind,
  type RuntimeControlPatch,
} from './runtimeControls';
import type { AgentInstance } from './types';

export type RuntimeControlsTrayProps = {
  instance: Pick<AgentInstance, 'service_tier' | 'fast_mode' | 'ultracode'>;
  controls: NativeModelControls | undefined;
  disabled?: boolean;
  variant?: 'popover' | 'dock';
  onChange: (patch: RuntimeControlPatch) => void;
};

/**
 * Independent speed (`service_tier` / `fast_mode`) and workflow (`ultracode`) controls.
 * Strictly renders only capabilities explicitly advertised in `controls` (`AGENTS.md §2.3`).
 */
export default function RuntimeControlsTray({
  instance,
  controls,
  disabled = false,
  variant = 'popover',
  onChange,
}: RuntimeControlsTrayProps) {
  if (!controls || !hasRuntimeControls(controls)) return null;

  const serviceTiers = controls.service_tiers ?? [];
  const activeServiceTier = effectiveServiceTier(instance, controls);
  const fastModeActive = effectiveFastMode(instance, controls);
  const ultracodeActive = effectiveUltracode(instance, controls);

  return (
    <div className={`runtime-controls-tray is-${variant}`} data-testid="runtime-controls-tray">
      {serviceTiers.length > 0 && (
        <div
          className="runtime-seg-group"
          role="radiogroup"
          aria-label="速度"
        >
          {serviceTiers.map(option => {
            const active = activeServiceTier === option.value;
            const speedKind = serviceTierSpeedKind(option.value);
            const label = serviceTierDisplayLabel(option.value, serviceTiers);
            return (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={active}
                data-checked={active ? 'true' : undefined}
                data-speed={speedKind ?? undefined}
                className="runtime-seg-btn"
                title={option.description || undefined}
                disabled={disabled}
                onClick={() => {
                  if (disabled || active) return;
                  onChange({ service_tier: option.value });
                }}
              >
                {speedKind && <FastBolt ultra={speedKind === 'ultrafast'} />}
                <span>{label}</span>
              </button>
            );
          })}
        </div>
      )}

      {(controls.fast_mode_supported || controls.ultracode_supported) && (
        <div className="runtime-toggle-group">
          {controls.fast_mode_supported && (
            <button
              type="button"
              className="runtime-toggle-pill is-speed"
              aria-pressed={fastModeActive}
              data-checked={fastModeActive ? 'true' : undefined}
              disabled={disabled}
              onClick={() => {
                if (disabled) return;
                onChange({ fast_mode: !fastModeActive });
              }}
            >
              <FastBolt />
              <span>快速模式</span>
            </button>
          )}
          {controls.ultracode_supported && (
            <button
              type="button"
              className="runtime-toggle-pill is-workflow"
              aria-pressed={ultracodeActive}
              data-checked={ultracodeActive ? 'true' : undefined}
              disabled={disabled}
              onClick={() => {
                if (disabled) return;
                onChange({ ultracode: !ultracodeActive });
              }}
            >
              <Workflow size={12} aria-hidden="true" />
              <span>Ultracode</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
}
