import type { NativeFormInput, NativeQuestion } from './types';

export function parseFormAnswer(text: string): Record<string, string[]> {
  try {
    const value: unknown = JSON.parse(text);
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
    if (!Object.values(value).every(item => Array.isArray(item) && item.length === 1 && typeof item[0] === 'string')) return {};
    return value as Record<string, string[]>;
  } catch { return {}; }
}

export function validFormAnswer(input: NativeFormInput, text: string): boolean {
  if (formAnswerIssue(input, text)) return false;
  const answers = parseFormAnswer(text);
  return input.questions.length > 0 && Object.keys(answers).length === input.questions.length && input.questions.every(question => {
    const value = Object.hasOwn(answers, question.id) ? answers[question.id][0] : undefined;
    return value !== undefined && !!value.trim()
      && (!question.options || question.allow_other || question.options.some(option => option.label === value));
  });
}

export function formAnswerIssue(input: NativeFormInput, text: string): string | null {
  if (new TextEncoder().encode(text).length > 16 * 1024) return '答复超过 16 KiB，请缩短文字后提交。中文等字符会占用多个字节。';
  const answers = parseFormAnswer(text);
  const invalid = input.questions.find(question => Object.hasOwn(answers, question.id) && /[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/.test(answers[question.id][0]));
  return invalid ? `“${invalid.header || invalid.question}”含有不可提交的控制字符，请删除这些字符；换行和制表符可以保留。` : null;
}

/** Preserve the stored transport answer; only its reading/copy representation changes. */
export function readableQuestionAnswer(text: string, input?: NativeQuestion['input']): string {
  if (input?.kind !== 'form' || !validFormAnswer(input, text)) return text;
  const answers = parseFormAnswer(text);
  return input.questions.map(question => `${question.header || question.question}：${answers[question.id][0]}`).join('\n');
}
