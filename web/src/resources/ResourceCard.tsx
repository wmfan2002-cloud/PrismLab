import type { ReactNode } from 'react';
import { ResourceIcon } from './ResourceRows';
import type { ResourceKind } from './types';

export type ResourceCardToggle = {
  checked: boolean;
  label: string;
  busy?: boolean;
  disabled?: boolean;
  onChange: (next: boolean) => void;
};

/** Compact accessible pill switch used on resource cards and detail footers. */
export function ResourceSwitch({
  checked,
  label,
  busy = false,
  disabled = false,
  onChange,
}: ResourceCardToggle) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-busy={busy || undefined}
      title={label}
      disabled={disabled || busy}
      className={`resource-switch${checked ? ' is-on' : ''}${busy ? ' is-busy' : ''}`}
      onClick={event => {
        event.stopPropagation();
        onChange(!checked);
      }}
    >
      <span className="resource-switch-thumb" aria-hidden />
    </button>
  );
}

export default function ResourceCard({
  kind,
  name,
  description,
  source,
  state,
  stateTone,
  badge,
  onOpen,
  action,
  toggle,
  disabled = false,
  pending = false,
}: {
  kind: ResourceKind;
  name: string;
  description: string;
  source: string;
  state?: string;
  stateTone?: 'neutral' | 'ok' | 'warning' | 'danger' | 'live';
  badge?: ReactNode;
  onOpen?: () => void;
  action?: ReactNode;
  toggle?: ResourceCardToggle;
  disabled?: boolean;
  pending?: boolean;
}) {
  const content = (
    <>
      <span className="resource-card-heading">
        <span className="resource-card-icon" data-kind={kind}>
          <ResourceIcon kind={kind} size={15} />
        </span>
        <span className="resource-card-title-group">
          <strong>{name}</strong>
          {badge}
        </span>
      </span>
      <span className="resource-card-description">{description}</span>
    </>
  );

  return (
    <article
      className={`resource-card${pending ? ' is-pending' : ''}${disabled ? ' is-disabled' : ''}`}
      data-kind={kind}
      data-disabled={disabled ? 'true' : undefined}
    >
      <div className="resource-card-top" data-has-toggle={toggle ? 'true' : undefined}>
        {onOpen ? (
          <button
            type="button"
            className="resource-card-open"
            aria-label={`查看 ${name} 详情`}
            onClick={onOpen}
          >
            {content}
          </button>
        ) : (
          <div className="resource-card-open" aria-busy={pending}>
            {content}
          </div>
        )}
        {toggle && (
          <div className="resource-card-switch-slot">
            <ResourceSwitch
              checked={toggle.checked}
              label={toggle.label}
              busy={toggle.busy}
              disabled={toggle.disabled}
              onChange={toggle.onChange}
            />
          </div>
        )}
      </div>
      <div className="resource-card-footer">
        <span className="resource-card-meta">
          <span className="resource-card-source" title={source}>
            {source}
          </span>
          {state && <small data-tone={stateTone}>{state}</small>}
        </span>
        {action && <div className="resource-card-actions">{action}</div>}
      </div>
    </article>
  );
}
