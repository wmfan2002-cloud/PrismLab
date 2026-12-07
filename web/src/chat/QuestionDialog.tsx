import { useEffect, useId, useRef, useState, type ChangeEvent, type ClipboardEvent, type DragEvent, type FormEvent, type MouseEvent as ReactMouseEvent, type ReactNode } from 'react';
import { ChevronLeft, ChevronRight, CircleAlert, FileText, Image, LoaderCircle, Paperclip, X } from 'lucide-react';
import { Button, Field, Modal, ModalFooter, Notice } from '../ui';
import { visibleControl } from '../ui/Modal';
import CommandNotice from './CommandNotice';
import { answererName, instanceName } from './labels';
import type { CommandState } from './useCommand';
import type { AgentInstance, ProjectSnapshot, QuestionRecord } from './types';
import type { ApiClient } from '../api';
import TaskIdentity from './TaskIdentity';
import TechnicalDetails from './TechnicalDetails';
import { nativeQuestionStatus } from './nativeQuestion';
import NativeQuestionFields, { type NativeQuestionFormState } from './NativeQuestionFields';
import { formAnswerIssue, parseFormAnswer, readableQuestionAnswer, validFormAnswer } from './nativeQuestionForm';

/** A file or screenshot the user attached to one open-text answer, owned by the caller's upload pipeline. */
export type QuestionAttachmentDraft = {
  id: string;
  name: string;
  mimeType?: string;
  sizeBytes?: number;
  status: 'uploading' | 'ready' | 'error';
  error?: string;
};

const EMPTY_ATTACHMENTS: readonly QuestionAttachmentDraft[] = [];

function attachmentSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function clipboardImages(clipboard: DataTransfer | null): File[] {
  if (!clipboard) return [];
  const files = [...(clipboard.files ?? [])].filter(file => file.type.startsWith('image/'));
  if (files.length > 0) return files;
  const items = clipboard.items;
  const pasted: File[] = [];
  for (let index = 0; index < (items?.length ?? 0); index += 1) {
    const item = items[index];
    if (item?.kind !== 'file' || !item.type.startsWith('image/')) continue;
    const file = item.getAsFile();
    if (file) pasted.push(file);
  }
  return pasted;
}

/**
 * Answer an executor question on the coordinator's behalf. The first effective answer wins; later answers stay as
 * records and never overwrite it, so a question that is no longer open keeps the input but cannot be submitted.
 */
export default function QuestionDialog({ question, record, taskLabel, open, answer, onAnswer, instances, command, connected, onSubmit, onCancel, onRetry, onClose, onReview, api, projectId, inline = false, focusRequest = 0, focusOnOpen = true, formState, onFormState, onDiscardDraft, draftReady = true, draftStatus, attachments, onAddAttachments, onRemoveAttachment }: {
  api?: ApiClient; projectId?: string; question: ProjectSnapshot['pending_questions'][number]; record?: QuestionRecord; taskLabel?: string; open: boolean; answer: string; onAnswer: (value: string) => void;
  instances: AgentInstance[]; command: CommandState; connected: boolean; onSubmit: () => void; onCancel?: () => void; onRetry?: () => void; onClose: () => void; onReview: () => Promise<void>;
  inline?: boolean; focusRequest?: number; focusOnOpen?: boolean; onDiscardDraft?: () => void;
  formState?: NativeQuestionFormState; onFormState?: (value: NativeQuestionFormState) => void;
  draftReady?: boolean; draftStatus?: ReactNode;
  attachments?: readonly QuestionAttachmentDraft[]; onAddAttachments?: (files: File[]) => void; onRemoveAttachment?: (id: string) => void;
}) {
  const body = useRef<HTMLDivElement>(null);
  const filePicker = useRef<HTMLInputElement>(null);
  const promptId = useId();
  const composing = useRef(false);
  const [dragActive, setDragActive] = useState(false);
  const [localForm, setLocalForm] = useState<NativeQuestionFormState>({ page: 0, other: {} });
  const draftForm = formState ?? localForm; const changeForm = onFormState ?? setLocalForm;
  const native = record?.native ?? question.native;
  const input = native?.input;
  const options = record?.options ?? question.options;
  const structured = !native && !!options?.length;
  const allowCustom = record?.allow_custom ?? question.allow_custom ?? true;
  const customDraft = draftForm.other[question.id];
  const custom = customDraft?.active || !!answer && !options?.some(option => option.label === answer);
  const customText = customDraft?.text ?? (custom ? answer : '');
  const sharedPromptId = input?.kind === 'form' && input.questions.length === 1 && input.questions[0].question.trim() === question.question.trim() ? promptId : undefined;
  const attachmentItems = attachments ?? EMPTY_ATTACHMENTS;
  // Questions that only accept predefined choices keep their cards clean: no attachment trigger, chips or paste handler.
  const openTextQuestion = !structured && input?.kind !== 'form' && input?.kind !== 'select';
  const attachmentUploading = attachmentItems.some(item => item.status === 'uploading');
  const attachmentError = attachmentItems.some(item => item.status === 'error');
  const attachmentReady = attachmentItems.some(item => item.status === 'ready');
  // An attachment-only draft is still the user's input: keep it readable and visible after the question closes.
  const readOnly = !open && answer === '' && attachmentItems.length === 0;
  const attachmentEditable = !readOnly && openTextQuestion;
  // An in-flight or failed upload must never be lost, so it blocks the answer until it finishes or is removed.
  const attachmentLock = attachmentEditable && (attachmentUploading || attachmentError);
  const attachmentAnswer = attachmentEditable && attachmentReady && !attachmentLock;
  const valid = structured ? !!answer.trim() && (allowCustom || !custom && options!.some(option => option.label === answer)) : input?.kind === 'form' ? validFormAnswer(input, answer) : input?.kind === 'select' ? input.options.includes(answer) : input?.kind === 'input' || !!answer.trim() || attachmentAnswer;
  const answerIssue = structured && custom && !allowCustom ? '当前问题接受所列选项，请重新选择答复。' : input?.kind === 'form' ? formAnswerIssue(input, answer) : null;
  const status = nativeQuestionStatus(record ?? question);
  const title = readOnly ? '问题与答复' : question.task_id ? '回答执行者问题' : '回答主控问题';
  const paginated = inline && !readOnly && input?.kind === 'form' && input.questions.length > 1;
  const count = paginated ? input.questions.length : 1;
  const page = Math.min(draftForm.page, count - 1);
  const previousFocus = useRef({ page, request: focusRequest });
  const answers = input?.kind === 'form' ? parseFormAnswer(answer) : {};
  const completed = input?.kind === 'form' ? input.questions.filter(item => validFormAnswer({ kind: 'form', questions: [item] }, JSON.stringify(Object.hasOwn(answers, item.id) ? { [item.id]: answers[item.id] } : {}))).length : 0;
  function movePage(next: number) { changeForm({ ...draftForm, page: Math.max(0, Math.min(next, count - 1)) }); }
  function pickAttachments(event: ChangeEvent<HTMLInputElement>) {
    const files = [...(event.currentTarget.files ?? [])];
    event.currentTarget.value = '';
    if (!open || command.locked) return;
    if (files.length > 0) onAddAttachments?.(files);
  }
  function pasteAttachments(event: ClipboardEvent<HTMLTextAreaElement>) {
    if (!attachmentEditable || !onAddAttachments || !open || command.locked) return;
    // Word, Excel, Notion and Feishu put text next to the preview image; that paste is text, not a screenshot.
    if ((event.clipboardData.getData?.('text/plain') ?? '').trim().length > 0) return;
    const images = clipboardImages(event.clipboardData);
    if (images.length === 0) return;
    event.preventDefault();
    onAddAttachments(images);
  }
  function removeAttachment(id: string, event: ReactMouseEvent<HTMLButtonElement>) {
    // A keyboard activation reports detail 0; pointer clicks keep the focus where the user clicked.
    const keyboard = event.detail === 0;
    const siblings = [...(event.currentTarget.closest('.question-attachment-list')?.querySelectorAll<HTMLButtonElement>('[data-attachment-remove]') ?? [])];
    const next = siblings[siblings.indexOf(event.currentTarget) + 1];
    onRemoveAttachment?.(id);
    if (!keyboard) return;
    window.requestAnimationFrame(() => {
      const fallback = body.current?.querySelector<HTMLElement>('.question-attachment-trigger') ?? null;
      (next?.isConnected ? next : fallback)?.focus({ preventScroll: true });
    });
  }
  function dropAttachments(event: DragEvent<HTMLDivElement>) {
    if (!attachmentEditable || !onAddAttachments || !open || command.locked) return;
    event.preventDefault();
    setDragActive(false);
    const files = [...(event.dataTransfer?.files ?? [])];
    if (files.length > 0) onAddAttachments(files);
  }
  function submit(event: FormEvent) {
    event.preventDefault();
    if (composing.current || !open || !connected || command.locked || command.conflict || !draftReady || attachmentLock) return;
    if (paginated && page < count - 1) { movePage(page + 1); return; }
    if (valid) onSubmit();
  }
  // Focus after the task drawer's close cleanup or full-pane layout exit has revealed the chat stage.
  useEffect(() => {
    const requested = previousFocus.current.page !== page || previousFocus.current.request !== focusRequest;
    previousFocus.current = { page, request: focusRequest };
    if (!inline || !body.current || !focusOnOpen && !requested) return;
    const focusTarget = () => {
      if (!body.current) return false;
      body.current.scrollTop = 0;
      const dock = body.current.closest<HTMLElement>('.chat-dock'); const card = body.current.closest<HTMLElement>('.composer-question-card');
      if (dock && card && dock.scrollHeight > dock.clientHeight) dock.scrollTop += card.getBoundingClientRect().top - dock.getBoundingClientRect().top;
      const controls = [...body.current.querySelectorAll<HTMLElement>('input:not(:disabled), textarea:not(:disabled)')].filter(visibleControl);
      const selected = controls.find(control => control instanceof HTMLInputElement && control.checked);
      const target = controls.find(control => control instanceof HTMLTextAreaElement) ?? selected ?? controls[0];
      target?.focus({ preventScroll: true });
      if (target) {
        const viewport = body.current.getBoundingClientRect(); const bounds = target.getBoundingClientRect();
        if (bounds.bottom > viewport.bottom - 8) body.current.scrollTop += bounds.bottom - viewport.bottom + 8;
        else if (bounds.top < viewport.top + 8) body.current.scrollTop += bounds.top - viewport.top - 8;
        return true;
      }
      return false;
    };
    if (focusTarget()) return;
    const frame = window.requestAnimationFrame(() => { focusTarget(); });
    return () => window.cancelAnimationFrame(frame);
  }, [inline, question.id, page, focusRequest, focusOnOpen]);
  const metadata = record && <div className="question-meta">
      {record.task_id && api && projectId ? <><p className="choice-help">提问者 {instanceName(instances, record.instance_id)}</p><TaskIdentity api={api} projectId={projectId} taskId={record.task_id} runId={record.run_id} revision={record.revision} instances={instances} connected={connected} additionalDetails={{ '问题 ID': record.id, '提问者 ID': record.instance_id }}/></> : <><p className="choice-help">{record.task_id ? `任务：${taskLabel || '任务名称未记录'}` : '主对话'}{record.revision !== null ? ` · r${record.revision}` : ''} · 提问者 {instanceName(instances, record.instance_id)}</p><TechnicalDetails values={{ '问题 ID': record.id, '任务 ID': record.task_id, '运行 ID': record.run_id, '提问者 ID': record.instance_id }}/></>}
      {record.dependent_work && <p>依赖答复的工作：{record.dependent_work}</p>}
      {record.answers.length > 0 && <div className="question-answers">{record.answers.map(item => <article className="submission" key={item.command_id}><strong>{item.effective ? '已生效答复' : '迟到答复（未覆盖）'} · {answererName(instances, item.answered_by)}</strong><p className="plain-text">{item.effective && native?.cancelled ? '已选择不回答并继续。' : readableQuestionAnswer(item.text, input) || '（空答复）'}</p><time>{new Date(item.answered_at_ms).toLocaleString('zh-CN')}</time></article>)}</div>}
    </div>;
  const inlineMetadata = record && <details className="technical-details question-details"><summary>问题详情</summary><div>
    <p className="choice-help">提问者 {instanceName(instances, record.instance_id)}{record.revision !== null ? ` · r${record.revision}` : ''}</p>
    {record.task_id && api && projectId && <TaskIdentity api={api} projectId={projectId} taskId={record.task_id} runId={record.run_id} revision={record.revision} instances={instances} connected={connected} additionalDetails={{ '问题 ID': record.id, '提问者 ID': record.instance_id }}/>}
    {record.dependent_work && <p>依赖答复的工作：{record.dependent_work}</p>}
    <dl className="fact-list"><div><dt>问题 ID</dt><dd><code>{record.id}</code></dd></div>{!record.task_id && <div><dt>提问者 ID</dt><dd><code>{record.instance_id}</code></dd></div>}</dl>
  </div></details>;
  const form = <form className="editor-form question-form" onSubmit={submit} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={event => {
    if (composing.current || event.nativeEvent.isComposing || event.keyCode === 229) {
      if (event.key === 'Enter') event.preventDefault();
      if (event.key === 'Enter' || event.key === 'Escape') event.stopPropagation();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key === 'Enter') {
      if (!open || !connected || command.locked || command.conflict || !draftReady || attachmentLock) return;
      if (paginated && page < count - 1) {
        event.preventDefault();
        movePage(page + 1);
        return;
      }
      if (valid) {
        event.preventDefault();
        onSubmit();
      }
    }
  }}><div className="modal-body question-dialog-body" ref={body}>
    {inline ? <p className="question-inline-text" id={promptId}>{question.question}</p> : <><p className="question-text" id={promptId}>{question.question}</p>{metadata}</>}
    {draftStatus}
    {readOnly && question.answer !== null && !record?.answers.length && <div className="question-answers"><article className="submission"><strong>已保存的答复</strong><p className="plain-text">{native?.cancelled ? '已选择不回答并继续。' : readableQuestionAnswer(question.answer, input) || '（空答复）'}</p></article></div>}
    {!readOnly && (structured ? <fieldset className="native-form-question" disabled={command.locked || !open} aria-describedby={promptId}><legend className="sr-only">选择答复</legend><div className="native-form-options">{options!.map((option, index) => <label key={option.label} className="native-form-option"><input type="radio" name={`question-${question.id}`} data-autofocus={index === 0 || undefined} checked={!custom && answer === option.label} onChange={() => { changeForm({ ...draftForm, other: { ...draftForm.other, [question.id]: { active: false, text: customText } } }); onAnswer(option.label); }}/><span><strong>{option.label}</strong>{option.description && <small>{option.description}</small>}</span></label>)}{allowCustom && <><label className="native-form-option"><input type="radio" name={`question-${question.id}`} checked={!!custom} onChange={() => { changeForm({ ...draftForm, other: { ...draftForm.other, [question.id]: { active: true, text: customText } } }); onAnswer(customText); }}/><span><strong>自定义答复</strong></span></label>{custom && <Field label="你的答复"><textarea rows={3} maxLength={16000} value={answer} onChange={event => { changeForm({ ...draftForm, other: { ...draftForm.other, [question.id]: { active: true, text: event.target.value } } }); onAnswer(event.target.value); }}/></Field>}</>}</div></fieldset> : input?.kind === 'form' ? <NativeQuestionFields input={input} answer={answer} onAnswer={onAnswer} disabled={command.locked || !open} paginated={paginated} sharedPromptId={sharedPromptId} state={{ ...draftForm, page }} onState={changeForm}/> : input?.kind === 'select' ? <fieldset className="profile-sources direct native-question-options" disabled={command.locked || !open}><legend>请选择</legend>{input.options.map((option, index) => <label key={option}><input type="radio" name={`question-${question.id}`} data-autofocus={index === 0 || undefined} checked={answer === option} onChange={() => onAnswer(option)}/><span>{option}</span></label>)}</fieldset>
      : <Field label="你的答复"><textarea data-autofocus rows={inline ? 3 : 5} required={!native && !attachmentAnswer} onPaste={attachmentEditable ? pasteAttachments : undefined} placeholder={input?.kind === 'input' ? input.placeholder ?? undefined : undefined} value={answer} onChange={event => onAnswer(event.target.value)} disabled={command.locked || !open} maxLength={16000}/></Field>)}
    {attachmentEditable && (attachmentItems.length > 0 || !!onAddAttachments) && <div
      className="question-attachments question-attachment-tray"
      data-has-items={attachmentItems.length > 0 ? 'true' : 'false'}
      data-status={attachmentError ? 'error' : attachmentUploading ? 'uploading' : attachmentReady ? 'ready' : 'idle'}
      data-drag-over={dragActive ? 'true' : undefined}
      onDragOver={onAddAttachments && open && !command.locked ? event => {
        if (event.dataTransfer?.types?.includes('Files')) {
          event.preventDefault();
          if (!dragActive) setDragActive(true);
        }
      } : undefined}
      onDragLeave={onAddAttachments ? event => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragActive(false);
      } : undefined}
      onDrop={onAddAttachments && open && !command.locked ? dropAttachments : undefined}
    >
      {attachmentItems.length > 0 && <div className="question-attachment-list" role="list" aria-label="随答复发送的附件">
        {attachmentItems.map(item => {
          const isImage = Boolean(item.mimeType?.startsWith('image/') || /\.(png|jpe?g|gif|webp|svg)$/i.test(item.name));
          return <span className="question-attachment-chip" data-attachment-status={item.status} role="listitem" key={item.id} title={item.error || item.name}>
            {item.status === 'uploading'
              ? <LoaderCircle size={12} className="question-attachment-icon question-attachment-spin" aria-hidden/>
              : item.status === 'error'
                ? <CircleAlert size={12} className="question-attachment-icon" aria-hidden/>
                : isImage
                  ? <Image size={12} className="question-attachment-icon" aria-hidden/>
                  : <FileText size={12} className="question-attachment-icon" aria-hidden/>}
            <span className="question-attachment-name">{item.name}</span>
            {item.sizeBytes !== undefined && <span className="question-attachment-size">{attachmentSize(item.sizeBytes)}</span>}
            {item.status === 'uploading' && <span className="question-attachment-state">上传中…</span>}
            {item.status === 'error' && <span className="question-attachment-state is-error">上传失败</span>}
            <button type="button" data-attachment-remove className="question-attachment-remove pointer-coarse:size-6" aria-label={`移除附件 ${item.name}`} disabled={command.locked || !open} onClick={event => removeAttachment(item.id, event)}><X size={12} aria-hidden/></button>
          </span>;
        })}
      </div>}
      {attachmentError && <Notice tone="warning" role="alert">有附件上传失败，请移除或重新添加后再提交。</Notice>}
      {attachmentUploading && <p className="choice-help" role="status">附件上传中，完成后可提交答复…</p>}
      {onAddAttachments && <div className="question-attachment-bar">
        <Button type="button" size="sm" variant="quiet" className="question-attachment-trigger" icon={<Paperclip size={14} strokeWidth={1.85} aria-hidden/>} disabled={command.locked || !open} onClick={() => filePicker.current?.click()}>添加文件或截图</Button>
        {attachmentItems.length > 0 && <span className="question-attachment-count">{attachmentItems.length} 项附件</span>}
        <span className="question-attachment-hint">也可直接粘贴截图或拖入文件</span>
        <input ref={filePicker} className="sr-only" type="file" multiple tabIndex={-1} aria-hidden="true" onChange={pickAttachments}/>
      </div>}
    </div>}
    {!readOnly && answerIssue && <Notice tone="warning" role="alert">{answerIssue}</Notice>}
    {status && (!inline || native?.response_delivery !== 'pending' || !open) && <Notice tone={native?.response_delivery === 'reconcile' || native?.response_delivery === 'not_queued' ? 'warning' : 'info'}>{status}</Notice>}
    {!readOnly && !inline && <p className="choice-help">{question.task_id ? '先到的答复生效，主控迟到的答复不会覆盖你的答复。' : '关闭此窗口不会取消提问。'}</p>}
    {!open && !readOnly && <Notice tone="warning">此问题已不再等待答复。你的输入仍保留。</Notice>}
    {!open && onDiscardDraft && <Button type="button" size="sm" variant="quiet" onClick={onDiscardDraft} disabled={command.locked}>清除草稿并收起</Button>}
    <CommandNotice command={command} connected={connected} onReview={onReview}/>
    {inline && inlineMetadata}
    {inline && record && record.answers.length > 0 && <div className="question-answers">{record.answers.map(item => <article className="submission" key={item.command_id}><strong>{item.effective ? '已生效答复' : '迟到答复（未覆盖）'} · {answererName(instances, item.answered_by)}</strong><p className="plain-text">{item.effective && native?.cancelled ? '已选择不回答并继续。' : readableQuestionAnswer(item.text, input) || '（空答复）'}</p><time>{new Date(item.answered_at_ms).toLocaleString('zh-CN')}</time></article>)}</div>}
  </div><ModalFooter context={!readOnly ? <span className="question-key-hint"><kbd>Ctrl+Enter</kbd> {paginated && page < count - 1 ? '下一题' : '提交'} · <kbd>Esc</kbd> {inline ? '收起' : '关闭'}</span> : undefined} className={inline ? 'question-actions' : 'question-dialog-footer'}>{native && open && onCancel && <Button type="button" variant={inline ? 'quiet' : 'secondary'} className="question-skip" onClick={onCancel} disabled={!connected || command.locked || command.conflict}>不回答并继续</Button>}{native?.response_delivery === 'not_queued' && !record?.closed_reason && onRetry && <Button type="button" onClick={onRetry} disabled={!connected || command.locked || command.conflict}>重试原答复</Button>}{paginated && page > 0 && <Button type="button" className="question-previous" icon={<ChevronLeft size={16}/>} onClick={() => movePage(page - 1)} disabled={command.locked} aria-label="上一题" title="上一题"/>}{paginated && page < count - 1 ? <Button type="button" variant="primary" icon={<ChevronRight size={16}/>} onClick={() => movePage(page + 1)} disabled={command.locked}>下一题</Button> : readOnly ? <Button onClick={onClose} disabled={command.locked}>关闭</Button> : <Button type="submit" variant="primary" busy={command.busy} disabled={!connected || !valid || command.locked || !open || command.conflict || !draftReady || attachmentLock}>提交答复</Button>}</ModalFooter></form>;
  return inline ? <section className="composer-question-card" aria-label={title} onKeyDown={event => { if (event.key === 'Escape' && !composing.current && !event.nativeEvent.isComposing && event.keyCode !== 229 && !event.defaultPrevented && !command.locked) { event.preventDefault(); event.stopPropagation(); onClose(); } }}><header><div><strong>{title}</strong>{paginated && <span className="question-progress" role="status">已答 {completed} / {count}</span>}</div><button type="button" onClick={onClose} disabled={command.locked} title="收起，保留答复草稿（Esc）">收起</button></header>{form}</section> : <Modal title={title} className="question-dialog" onClose={onClose} closeDisabled={command.locked}>{form}</Modal>;
}
