import { createContext, useContext, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

export const PageActionsTarget = createContext<HTMLElement | null>(null);

/** Secondary pages use the shell's one header; standalone surfaces retain their local actions. */
export default function PageActions({ children }: { children: ReactNode }) {
  const target = useContext(PageActionsTarget);
  return target ? createPortal(<div className="shell-page-action-group">{children}</div>, target) : <>{children}</>;
}
