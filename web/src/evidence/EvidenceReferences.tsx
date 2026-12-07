import { useMemo } from 'react';
import { AtSign, BookOpenText, Library, X } from 'lucide-react';
import type { MemberMention } from '../chat/types';
import { useEvidenceContext } from './context';
import { evidenceKey, evidenceLocationLabel } from './types';
import { fileReferenceKey, resourceReferenceKey, type DraftReferences } from './useDraftReferences';
import type { WorkspaceFileReference, WorkspaceFileTarget } from '../files/types';
import { useTranscript } from '../chat/transcript/context';
import {
  AttachmentPreviewCards,
  isImageAttachment,
  type RichAttachmentItem,
} from './AttachmentPreviewCards';

/** Workspace file reference with optional client-side preview metadata (bytes, previewUrl, mime). */
export type EnrichedFileReference = WorkspaceFileReference & {
  bytes?: number;
  previewUrl?: string;
  mime?: string;
};

export type DraftReferencesView = Omit<DraftReferences, 'files'> & {
  files?: ReadonlyArray<EnrichedFileReference>;
};

function fileBasename(path: string): string {
  const normalized = path.replace(/\\/g, '/');
  return normalized.split('/').pop() || normalized;
}

function formatLineRange(line?: number, endLine?: number): string | undefined {
  if (!line) return undefined;
  return `第 ${line}${endLine && endLine !== line ? `–${endLine}` : ''} 行`;
}

function toRichAttachmentItems(files: ReadonlyArray<EnrichedFileReference>): RichAttachmentItem[] {
  return files.map(item => {
    const lineRange = formatLineRange(item.line, item.end_line);
    const image = isImageAttachment(item.path, item.mime);
    return {
      key: fileReferenceKey(item),
      path: item.path,
      name: fileBasename(item.path),
      bytes: item.bytes,
      mime: item.mime,
      previewUrl: item.previewUrl,
      lineRange,
      kind: image && (item.previewUrl || item.line === undefined) ? 'image' : 'file',
    };
  });
}

export { MessageEvidence, type MessageEvidenceProps } from './MessageEvidence';

export function MessageFiles({ values }: { values?: ReadonlyArray<EnrichedFileReference> }) {
  const { onOpenFile, fileActionsDisabled } = useTranscript();
  const { items, byKey } = useMemo(() => {
    if (!values?.length) return { items: [] as RichAttachmentItem[], byKey: new Map<string, EnrichedFileReference>() };
    const map = new Map<string, EnrichedFileReference>();
    for (const entry of values) map.set(fileReferenceKey(entry), entry);
    return { items: toRichAttachmentItems(values), byKey: map };
  }, [values]);

  if (!items.length) return null;
  return (
    <div className="message-evidence message-files" aria-label="消息引用的工作区文件">
      <AttachmentPreviewCards
        items={items}
        variant="compact"
        openDisabled={!onOpenFile || fileActionsDisabled}
        onOpenFile={item => {
          const ref = byKey.get(item.key);
          onOpenFile?.({ path: item.path, line: ref?.line, endLine: ref?.end_line });
        }}
      />
    </div>
  );
}

/** `members` are the @ picks still written in the text: a chip shows which names are structural, not just typed. */
export function EvidenceDrafts({ value, disabled, onRemove, onRemoveResource, members, onRemoveMember, onRemoveFile, onOpenFile }: {
  value: DraftReferencesView; disabled: boolean; onRemove: (id: string) => void; onRemoveResource: (id: string) => void;
  members?: MemberMention[]; onRemoveMember?: (instanceId: string) => void;
  onRemoveFile?: (id: string) => void; onOpenFile?: (target: WorkspaceFileTarget) => void;
}) {
  const context = useEvidenceContext();
  const { fileItems, filesByKey } = useMemo(() => {
    const files = value.files;
    if (!files?.length) return { fileItems: [] as RichAttachmentItem[], filesByKey: new Map<string, EnrichedFileReference>() };
    const map = new Map<string, EnrichedFileReference>();
    for (const entry of files) map.set(fileReferenceKey(entry), entry);
    return { fileItems: toRichAttachmentItems(files), filesByKey: map };
  }, [value.files]);

  if (!value.evidence.length && !value.resources.length && !members?.length && !fileItems.length) return null;
  return <div className="evidence-drafts" aria-label="随消息发送的引用">
    {value.evidence.map(item => <div className="evidence-draft" key={evidenceKey(item.reference)}><button type="button" onClick={() => context?.open(item.reference)} title={item.preview} disabled={!context}><BookOpenText size={14}/><span>{item.title} · {evidenceLocationLabel(item.reference)}</span></button><button type="button" aria-label={`移除引用：${item.title}`} disabled={disabled} onClick={() => onRemove(evidenceKey(item.reference))}><X size={13}/></button></div>)}
    {value.resources.map(item => <div className="evidence-draft" key={resourceReferenceKey(item)}><span className="resource-proposal"><Library size={14}/>{item.name} · {item.version ? `v${item.version}` : '原生记录'} · 使用提议</span><button type="button" aria-label={`移除资源提议：${item.name}`} disabled={disabled} onClick={() => onRemoveResource(resourceReferenceKey(item))}><X size={13}/></button></div>)}
    {members?.map(item => <div className="evidence-draft" key={`member:${item.instance_id}`}><span className="resource-proposal" title="项目助手会把这条消息的工作交给点名的成员"><AtSign size={14}/>{item.label} · 已点名</span>{onRemoveMember && <button type="button" aria-label={`移除点名：${item.label}`} title="移除后，正文里的 @ 只是普通文字" disabled={disabled} onClick={() => onRemoveMember(item.instance_id)}><X size={13}/></button>}</div>)}
    {!!fileItems.length && (
      <AttachmentPreviewCards
        items={fileItems}
        variant="composer"
        disabled={disabled}
        openDisabled={!onOpenFile}
        onOpenFile={item => {
          const ref = filesByKey.get(item.key);
          onOpenFile?.({ path: item.path, line: ref?.line, endLine: ref?.end_line });
        }}
        onRemove={onRemoveFile}
        removeLabel={item => `移除文件引用：${item.path}`}
      />
    )}
  </div>;
}
