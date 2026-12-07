import type { ReactNode } from 'react';

/**
 * Labelled form control: the label wraps the control, so the label text (plus the hint) is its accessible name.
 * Put the `<input>`, `<textarea>` or `<select>` as children.
 */
export function Field({ label, hint, className, children }: { label: ReactNode; hint?: ReactNode; className?: string; children: ReactNode }) {
  return <label className={className ? `field ${className}` : 'field'}>{label}{hint && <> <span className="field-hint">{hint}</span></>}{children}</label>;
}
