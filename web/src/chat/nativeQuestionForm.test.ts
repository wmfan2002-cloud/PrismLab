import { expect, it } from 'vitest';
import type { NativeFormInput } from './types';
import { parseFormAnswer, readableQuestionAnswer, validFormAnswer } from './nativeQuestionForm';

const form: NativeFormInput = { kind: 'form', questions: [
  { id: 'method', header: '方法', question: '选择比较方法', options: [{ label: '重排', description: '质量优先' }, { label: '检索', description: '速度优先' }], allow_other: false },
  { id: 'scope', header: '范围', question: '说明样本范围', options: null, allow_other: false },
] };
const answer = JSON.stringify({ method: ['重排'], scope: ['固定样本\n先核对输入'] });

it('validates exact, single answers and renders structured answers for reading without changing storage', () => {
  expect(validFormAnswer(form, answer)).toBe(true);
  expect(readableQuestionAnswer(answer, form)).toBe('方法：重排\n范围：固定样本\n先核对输入');
  expect(readableQuestionAnswer('原生自由输入', { kind: 'input', placeholder: null })).toBe('原生自由输入');
  expect(readableQuestionAnswer('旧记录', form)).toBe('旧记录');
});

it.each(['', 'null', '[]', '{', '{"method":"重排"}', '{"method":["重排","检索"]}'])('rejects malformed or multi-answer form drafts: %s', text => {
  expect(parseFormAnswer(text)).toEqual({});
  expect(validFormAnswer(form, text)).toBe(false);
});

it('requires every question, rejects unknown ids/options, blank free input, unsafe controls and oversized utf8', () => {
  for (const value of [{ method: ['重排'] }, { method: ['重排'], extra: ['样本'] }, { method: ['未知'], scope: ['样本'] },
    { method: ['重排'], scope: ['  '] }, { method: ['重排'], scope: ['a\u0000b'] }, { method: ['重排'], scope: ['样'.repeat(6000)] }]) {
    expect(validFormAnswer(form, JSON.stringify(value))).toBe(false);
  }
  expect(validFormAnswer({ kind: 'form', questions: [] }, '{}')).toBe(false);
  const other: NativeFormInput = { kind: 'form', questions: [{ ...form.questions[0], allow_other: true }] };
  expect(validFormAnswer(other, '{"method":["自定义方法"]}')).toBe(true);
  expect(readableQuestionAnswer('{"method":["自定义方法"]}', { kind: 'form', questions: [{ ...other.questions[0], header: '' }] })).toBe('选择比较方法：自定义方法');
});
