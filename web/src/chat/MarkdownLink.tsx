import { Children, isValidElement, type ReactNode } from 'react';
import { FileText } from 'lucide-react';
import MessageActions from './MessageActions';
import { safeExternalUrl, workspaceFileReference } from './markdownLinks';
import { useTranscript } from './transcript/context';

function labelText(value: ReactNode): string { return Children.toArray(value).map(child => isValidElement<{ children?: ReactNode }>(child) ? labelText(child.props.children) : String(child)).join(''); }

export default function MarkdownLink({ href, children }: { href?: string; children?: ReactNode }) {
  const { onOpenFile, fileActionsDisabled } = useTranscript();
  const external = href && safeExternalUrl(href);
  if (external) return <a href={external} target="_blank" rel="noopener noreferrer">{children}</a>;
  const reference = href ? workspaceFileReference(href) : null;
  if (!reference) return <span className="message-inert-link">{children}</span>;
  const { target, display } = reference;
  const label = labelText(children); const same = !label || label === display || label === target.path;
  return <span className="message-file-reference">{onOpenFile ? <button type="button" className="workspace-file-link" data-quote-content title={`在右栏阅读 ${display}`} disabled={fileActionsDisabled} onClick={() => onOpenFile(target)}><FileText size={14} aria-hidden/><span>{label ? children : display}</span></button> : !same && <span>{children}</span>}{(!onOpenFile || !same) && <code>{display}</code>}<MessageActions text={display} label="复制文件路径"/></span>;
}
