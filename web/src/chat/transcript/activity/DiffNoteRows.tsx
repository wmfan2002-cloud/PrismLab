import { useEffect, useMemo, useRef, type KeyboardEvent } from 'react';
import { MessageSquare, Send } from 'lucide-react';
import { Button, StatusChip } from '../../../ui';
import type { ChipTone } from '../../../ui/StatusChip';
import CommandNotice from '../../CommandNotice';
import { messageDeliveryLabel, messageRetirement } from '../../messageDelivery';
import type { FeedMessage } from '../../feed/types';
import { useTranscript } from '../context';
import type { DiffNoteChannel } from './DiffNoteContext';
import type { DiffLine } from './DiffView';
import { composingKey } from '../../ComposerSelectors';
import { covers, describeLocation, MESSAGE_MAX_BYTES, NOTE_MAX_CHARS, parseDiffNote, utf8Bytes, type DiffNote } from './diffNotes';

const TONE: Record<FeedMessage['delivery'], ChipTone> = { queued: 'neutral', writing: 'blue', accepted: 'teal', processed: 'green', reconcile: 'amber', failed: 'amber' };

/**
 * Inline editor under the selected lines; the Run owns both the draft and the command across disclosures.
 * Esc cancels without closing the surrounding dialog; Ctrl/⌘+Enter sends. While a send is pending or its result is
 * unknown the selection is locked, so "重试原请求" always resends the same command and text.
 */
export function DiffNoteEditor({ channel, draftKey, location, compose, draft, onDraft, onClose, autoFocus = true }: {
  channel: DiffNoteChannel; location: string; compose: (note: string) => string;
  draftKey: string; draft: string; onDraft: (value: string) => void; onClose: () => void; autoFocus?: boolean;
}) {
  const command = channel.commandKey === draftKey ? channel.command : null;
  const locked = channel.command.locked;
  const box = useRef<HTMLDivElement>(null);
  const composing = useRef(false);
  // Reveal the whole editor (actions included) inside the diff's own scroll area and the run view.
  useEffect(() => { if (autoFocus) box.current?.scrollIntoView?.({ block: 'nearest' }); }, [autoFocus]);
  const text = draft.trim() ? compose(draft) : '';
  const tooLong = utf8Bytes(text) > MESSAGE_MAX_BYTES;
  const ready = !!text && !tooLong && !channel.blocked && channel.connected && !locked && !command?.conflict;
  function send() {
    if (!ready) return;
    channel.submit(draftKey, text);
  }
  function keyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (composingKey(event, composing.current)) return;
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); if (!locked) onClose(); }
    else if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) { event.preventDefault(); send(); }
  }
  return <div ref={box} className="diff-note-editor" role="group" aria-label={`对${location}写意见`}>
    <p className="diff-note-target"><MessageSquare size={14} aria-hidden/>{location}</p>
    <textarea aria-label="差异行意见" rows={3} autoFocus={autoFocus} data-autofocus={autoFocus || undefined} value={draft} maxLength={NOTE_MAX_CHARS} disabled={locked} placeholder="写下对这些行的意见…" onChange={event => onDraft(event.target.value)} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={keyDown}/>
    {(channel.blocked || !channel.connected) && <p className="diff-note-help" role="status">{channel.blocked ?? '连接已断开，恢复后再发送。'}</p>}
    {tooLong && <p className="diff-note-help" role="status">意见连同所引代码超过消息上限，请缩短意见或少选几行。</p>}
    {command && <CommandNotice command={command} onReview={channel.onReview} connected={channel.connected}/>}
    <div className="diff-note-actions"><span className="diff-note-help">发给此运行的执行者并同步主控；改要求请用修订</span>
      <Button size="sm" variant="quiet" disabled={locked} onClick={onClose}>取消</Button>
      <Button size="sm" variant="primary" icon={<Send size={14}/>} busy={command?.busy} disabled={!ready} title="发送意见（Ctrl+Enter）" onClick={send}>发送意见</Button></div>
  </div>;
}

export type PlacedNote = { key: string; note: DiffNote; message?: FeedMessage; lines: number[] };

/**
 * Notes on this diff: saved user messages of the same task and Run that parse as a note on this record and file, then
 * notes this view saved whose message has not been read back yet. `lines` are the parsed diff indices they cover.
 */
export function useDiffNotes(channel: DiffNoteChannel | null, activityId: string, path: string, lines: DiffLine[]): PlacedNote[] {
  return useMemo(() => {
    if (!channel) return [];
    const saved = Object.values(channel.messages).filter(item => item.author === 'user' && item.task_id === channel.taskId && item.run_id === channel.runId
      && (item.target_run === undefined || item.target_run === channel.runId))
      .map(item => ({ key: item.id, text: item.text, message: item as FeedMessage | undefined }));
    const local = channel.sent.map(item => ({ key: `sent:${item.commandId}`, text: item.text, message: undefined }));
    return [...saved, ...local].flatMap(({ key, text, message }) => {
      const note = parseDiffNote(text);
      if (!note || note.activityId !== activityId || note.path !== path || note.runId !== channel.runId) return [];
      return [{ key, note, message, lines: lines.flatMap((line, index) => covers(note, line) ? [index] : []) }];
    });
  }, [channel, activityId, path, lines]);
}

/** A saved note beside its lines; the delivery state comes from the Run records and is never assumed. */
export function DiffNoteMarker({ placed }: { placed: PlacedNote }) {
  const { instances } = useTranscript(); const { message, note } = placed;
  const recipient = message?.recipient ? instances.find(item => item.instance_id === message.recipient)?.label : undefined;
  const retired = message && messageRetirement(message);
  const delivery = message && messageDeliveryLabel(message);
  const state = !message ? '已保存 · 投递状态读取中' : delivery ? `${delivery}${recipient ? ` · ${retired ? '目标' : '发往'} ${recipient}` : ''}` : '已保存';
  return <div className="diff-note-card">
    <MessageSquare size={14} aria-hidden className="diff-note-icon"/>
    <div className="diff-note-body">
      <p className="diff-note-meta"><span>意见 · {describeLocation(note)}</span><StatusChip tone={retired ? 'muted' : message ? TONE[message.delivery] : 'muted'} dot>{state}</StatusChip></p>
      <p className="diff-note-text">{note.note}</p>
    </div>
  </div>;
}
