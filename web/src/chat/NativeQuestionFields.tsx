import { useState } from 'react';
import { Field } from '../ui';
import type { NativeFormInput } from './types';
import { parseFormAnswer } from './nativeQuestionForm';

export type NativeQuestionFormState = { page: number; other: Record<string, { active: boolean; text: string }> };

export default function NativeQuestionFields({ input, answer, onAnswer, disabled, paginated = false, sharedPromptId, state, onState }: {
  input: NativeFormInput; answer: string; onAnswer: (value: string) => void; disabled: boolean;
  paginated?: boolean; sharedPromptId?: string; state?: NativeQuestionFormState; onState?: (value: NativeQuestionFormState) => void;
}) {
  const [local, setLocal] = useState<NativeQuestionFormState>({ page: 0, other: {} });
  const form = state ?? local; const change = onState ?? setLocal;
  const answers = parseFormAnswer(answer);
  return <div className="native-question-form">{input.questions.map((question, index) => <FormQuestion key={question.id} question={question} index={index}
    hidden={paginated && index !== form.page} count={paginated ? input.questions.length : undefined} sharedPromptId={input.questions.length === 1 ? sharedPromptId : undefined} otherState={form.other[question.id]}
    onOther={value => change({ ...form, other: { ...form.other, [question.id]: value } })}
    answer={Object.hasOwn(answers, question.id) ? answers[question.id][0] : undefined} disabled={disabled}
    onAnswer={value => onAnswer(JSON.stringify({ ...answers, [question.id]: [value] }))}/>)}</div>;
}

function FormQuestion({ question, index, answer, onAnswer, disabled, hidden, count, sharedPromptId, otherState, onOther }: {
  question: NativeFormInput['questions'][number]; index: number; answer?: string; onAnswer: (value: string) => void; disabled: boolean;
  hidden: boolean; count?: number; sharedPromptId?: string; otherState?: { active: boolean; text: string }; onOther: (value: { active: boolean; text: string }) => void;
}) {
  const unmatched = answer !== undefined && !question.options?.some(option => option.label === answer);
  const other = otherState?.active || unmatched;
  const otherDraft = otherState?.text ?? (unmatched ? answer : '') ?? '';
  const autofocus = !hidden && (count !== undefined || index === 0);
  return <fieldset className="native-form-question" disabled={disabled} hidden={hidden} aria-describedby={sharedPromptId}>
    <legend><span>{count ? `${index + 1} / ${count}` : index + 1}</span>{question.header || '问题'}</legend>
    {!sharedPromptId && <p>{question.question}</p>}
    {question.options ? <div className="native-form-options">{question.options.map((option, optionIndex) => <label key={option.label} className="native-form-option">
      <input type="radio" name={`native-form-${question.id}`} data-autofocus={autofocus && optionIndex === 0 || undefined}
        checked={!other && answer === option.label} onChange={() => { onOther({ active: false, text: otherDraft }); onAnswer(option.label); }}/>
      <span><strong>{option.label}</strong>{option.description && <small>{option.description}</small>}</span>
    </label>)}{question.allow_other && <><label className="native-form-option"><input type="radio" name={`native-form-${question.id}`} checked={other}
      onChange={() => { onOther({ active: true, text: otherDraft }); onAnswer(otherDraft); }}/><span><strong>其他答复</strong></span></label>
      {other && <Field label={`${question.header || question.question} · 其他答复`}><textarea rows={3} value={answer ?? ''} onChange={event => { onOther({ active: true, text: event.target.value }); onAnswer(event.target.value); }} maxLength={16000}/></Field>}</>}</div>
      : <Field label={question.header || question.question}><textarea data-autofocus={autofocus || undefined} rows={3} value={answer ?? ''} onChange={event => onAnswer(event.target.value)} maxLength={16000}/></Field>}
  </fieldset>;
}
