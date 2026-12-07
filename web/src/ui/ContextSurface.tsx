import { useId, type ComponentProps } from 'react';
import { X } from 'lucide-react';
import { Modal } from './Modal';
import { IconButton } from './Button';

type Props = ComponentProps<typeof Modal> & { embedded?: boolean };

/** The same feature can live in a chat inspector or retain its existing standalone dialog. */
export function ContextSurface({ embedded = false, ...props }: Props) {
  return embedded ? <InlineSurface {...props}/> : <Modal {...props}/>;
}

function InlineSurface({ title, subtitle, actions, children, onClose, closeDisabled = false, active = true, className = '' }: ComponentProps<typeof Modal>) {
  const titleId = useId();
  return <section className={`context-surface ${className}`} hidden={!active} inert={!active} aria-labelledby={titleId} data-context-surface onKeyDown={event => {
    if (event.target instanceof Element && event.target.closest('[role="dialog"]')) return;
    if (event.key !== 'Escape' || event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229) return;
    event.preventDefault(); event.stopPropagation();
    if (!closeDisabled) onClose();
  }}>
    <header className="context-surface-heading"><div><h2 id={titleId} tabIndex={-1} data-surface-heading>{title}</h2>{subtitle && <div className="context-surface-subtitle">{subtitle}</div>}</div><div className="context-surface-actions">{actions}<IconButton label={`收起${title}`} icon={<X size={17}/>} onClick={onClose} disabled={closeDisabled}/></div></header>
    {children}
  </section>;
}
