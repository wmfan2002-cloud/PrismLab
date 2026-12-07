import { describe, expect, it } from 'vitest';
import {
  DEFAULT_CONVERSATION_TITLES,
  deriveConversationTitle,
  isDefaultConversationTitle,
  shouldAutoTitleConversation,
} from './autoConversationTitle';

describe('isDefaultConversationTitle', () => {
  it('matches default and numbered placeholder titles case-insensitively', () => {
    expect(isDefaultConversationTitle('新对话')).toBe(true);
    expect(isDefaultConversationTitle('  新对话 2  ')).toBe(true);
    expect(isDefaultConversationTitle('新对话 12')).toBe(true);
    expect(isDefaultConversationTitle('主要对话')).toBe(true);
    expect(isDefaultConversationTitle('New conversation')).toBe(true);
    expect(isDefaultConversationTitle('new conversation 4')).toBe(true);
    expect(isDefaultConversationTitle('New chat')).toBe(true);
    expect(isDefaultConversationTitle('New chat 3')).toBe(true);
    expect(isDefaultConversationTitle('Primary conversation')).toBe(true);
    expect(isDefaultConversationTitle('primary conversation 2')).toBe(true);

    expect(isDefaultConversationTitle('新对话 2 自定义')).toBe(false);
    expect(isDefaultConversationTitle('显著性检验')).toBe(false);
    expect(isDefaultConversationTitle('')).toBe(false);
    expect(isDefaultConversationTitle(null)).toBe(false);
  });
});

describe('shouldAutoTitleConversation', () => {
  it('accepts every known and numbered placeholder name, ignoring surrounding whitespace', () => {
    expect(DEFAULT_CONVERSATION_TITLES.has('新对话')).toBe(true);
    expect(DEFAULT_CONVERSATION_TITLES.has('New conversation')).toBe(true);
    expect(DEFAULT_CONVERSATION_TITLES.has('New chat')).toBe(true);
    expect(DEFAULT_CONVERSATION_TITLES.has('主要对话')).toBe(true);
    expect(DEFAULT_CONVERSATION_TITLES.has('Primary conversation')).toBe(true);

    expect(shouldAutoTitleConversation('新对话', false)).toBe(true);
    expect(shouldAutoTitleConversation('  新对话  ', false)).toBe(true);
    expect(shouldAutoTitleConversation('新对话 2', false)).toBe(true);
    expect(shouldAutoTitleConversation('New chat 3', false)).toBe(true);
    expect(shouldAutoTitleConversation('New conversation', false)).toBe(true);
    expect(shouldAutoTitleConversation('new conversation 2', false)).toBe(true);
    expect(shouldAutoTitleConversation('New chat', false)).toBe(true);
    expect(shouldAutoTitleConversation('主要对话', false)).toBe(true);
    expect(shouldAutoTitleConversation('Primary conversation', false)).toBe(true);
  });

  it('auto-titles the default/primary conversation by default unless allowPrimary is false', () => {
    expect(shouldAutoTitleConversation('新对话', true)).toBe(true);
    expect(shouldAutoTitleConversation('主要对话', true)).toBe(true);
    expect(shouldAutoTitleConversation('New conversation', true)).toBe(true);
    expect(shouldAutoTitleConversation('Primary conversation', true)).toBe(true);

    expect(shouldAutoTitleConversation('主要对话', true, { allowPrimary: false })).toBe(false);
    expect(shouldAutoTitleConversation('Primary conversation', true, { allowPrimary: false })).toBe(false);
    expect(shouldAutoTitleConversation('主要对话', true, { allowPrimary: true })).toBe(true);
    expect(shouldAutoTitleConversation('新对话', true, { isScratch: true })).toBe(true);
    expect(shouldAutoTitleConversation('主要对话', true, { isScratch: true })).toBe(true);
    expect(shouldAutoTitleConversation('自定义标题', true, { allowPrimary: true, isScratch: true })).toBe(false);
  });

  it('never overwrites a name the user chose', () => {
    expect(shouldAutoTitleConversation('显著性检验', false)).toBe(false);
    expect(shouldAutoTitleConversation('  experiment-42 ', false)).toBe(false);
    expect(shouldAutoTitleConversation('新对话 2 自定义', false)).toBe(false);
    expect(shouldAutoTitleConversation('自定义独立对话', false, { isScratch: true })).toBe(false);
  });

  it('treats a missing or empty name as not auto-titleable', () => {
    expect(shouldAutoTitleConversation(null, false)).toBe(false);
    expect(shouldAutoTitleConversation(undefined, false)).toBe(false);
    expect(shouldAutoTitleConversation('   ', false)).toBe(false);
    expect(shouldAutoTitleConversation('', true, { allowPrimary: true, isScratch: true })).toBe(false);
  });
});

describe('deriveConversationTitle', () => {
  it('strips Chinese conversational filler openings and trailing punctuation while keeping core intent', () => {
    expect(deriveConversationTitle('请帮我分析这批实验数据，看看是否存在显著差异。'))
      .toBe('分析这批实验数据，看看是否存在显著差异');
    expect(deriveConversationTitle('帮我重构左侧栏布局')).toBe('重构左侧栏布局');
    expect(deriveConversationTitle('能不能排查一下构建失败的原因？')).toBe('排查一下构建失败的原因');
    expect(deriveConversationTitle('请问如何配置自定义模型 Provider？')).toBe('如何配置自定义模型 Provider');
    expect(deriveConversationTitle('你好，帮我看下这个报错日志。')).toBe('这个报错日志');
    expect(deriveConversationTitle('取回实验结果？')).toBe('取回实验结果');
    expect(deriveConversationTitle('分析数据：')).toBe('分析数据');
  });

  it('does not corrupt real words starting with similar prefixes or lone fillers', () => {
    expect(deriveConversationTitle('请求超时怎么排查？')).toBe('请求超时怎么排查');
    expect(deriveConversationTitle('你好世界测试')).toBe('你好世界测试');
    expect(deriveConversationTitle('请问')).toBe('请问');
  });

  it('strips English greetings and request fillers and keeps only the first sentence', () => {
    expect(deriveConversationTitle('Hi, can you fix the login bug? Then add tests.'))
      .toBe('Fix the login bug');
    expect(deriveConversationTitle('Hello, please review api.ts changes'))
      .toBe('Review api.ts changes');
    expect(deriveConversationTitle('Hi, useEffect fires twice'))
      .toBe('useEffect fires twice');
    expect(deriveConversationTitle('Help me analyze the survey data. Then summarize it.'))
      .toBe('Analyze the survey data');
    expect(deriveConversationTitle('Compare both groups. Then explain the difference.'))
      .toBe('Compare both groups');
  });

  it('strips markdown headings, quotes, task checkboxes, links, images, rules and list markers', () => {
    expect(deriveConversationTitle('## 实验结果\n\n正文从这里开始')).toBe('实验结果');
    expect(deriveConversationTitle('# Experiment notes\nsecond line')).toBe('Experiment notes');
    expect(deriveConversationTitle('> **注意**：先核对数据\n再继续')).toBe('注意：先核对数据');
    expect(deriveConversationTitle('- [x] 第一步：读取数据\n- [ ] 第二步：清洗')).toBe('第一步：读取数据');
    expect(deriveConversationTitle('1. 复现基线实验')).toBe('复现基线实验');
    expect(deriveConversationTitle('---\n查看 [接口文档](https://example.com/api) 与 ~~旧方案~~'))
      .toBe('查看 接口文档 与 旧方案');
    expect(deriveConversationTitle('![架构图](https://example.com/arch.png) 评审'))
      .toBe('架构图 评审');
  });

  it('ignores fenced code blocks pasted alongside the request', () => {
    expect(deriveConversationTitle('```python\nprint(1)\n```\n请帮我解读这段输出的含义'))
      .toBe('解读这段输出的含义');
    expect(deriveConversationTitle('~~~bash\necho hi\n~~~\n检查脚本权限'))
      .toBe('检查脚本权限');
    expect(deriveConversationTitle('```\nprint(1)\n```')).toBeNull();
  });

  it('strips leading @mentions but keeps the addressed content', () => {
    expect(deriveConversationTitle('@Codex 请帮我检查这条假设')).toBe('检查这条假设');
    expect(deriveConversationTitle('@张三 @李四 比较两组结果')).toBe('比较两组结果');
    expect(deriveConversationTitle('@Codex')).toBe('Codex');
  });

  it('takes the first non-empty line of a multiline prompt', () => {
    expect(deriveConversationTitle('第一行没有标点\n第二行补充说明')).toBe('第一行没有标点');
    expect(deriveConversationTitle('\n\n   \n真正的第一行\n下一行')).toBe('真正的第一行');
  });

  it('prefers a complete comma clause when an overlong sentence splits naturally', () => {
    expect(
      deriveConversationTitle(
        '帮我排查一下为什么构建在 Windows 上失败，并且更新一下相关的脚本和文档说明',
      ),
    ).toBe('排查一下为什么构建在 Windows 上失败');
  });

  it('truncates long CJK and emoji titles by Unicode code points within the 18–26 char budget', () => {
    const cjk = deriveConversationTitle('实'.repeat(40));
    expect(cjk).not.toBeNull();
    expect(Array.from(cjk ?? '')).toHaveLength(25);
    expect(cjk?.endsWith('…')).toBe(true);
    expect(cjk?.startsWith('实'.repeat(24))).toBe(true);

    const emoji = deriveConversationTitle(`分析${'😀'.repeat(40)}结束`);
    expect(emoji).not.toBeNull();
    expect(Array.from(emoji ?? '')).toHaveLength(25);
    expect(emoji?.startsWith('分析😀')).toBe(true);
    expect(emoji?.endsWith('…')).toBe(true);
  });

  it('cuts Latin titles on a word boundary and honours a custom limit', () => {
    expect(deriveConversationTitle('Summarize the weekly report for leadership'))
      .toBe('Summarize the weekly…');
    expect(deriveConversationTitle('Analyze the survey data thoroughly', 12)).toBe('Analyze the…');
    expect(deriveConversationTitle('abcdefghij', 5)).toBe('abcde…');
  });

  it('returns null when nothing meaningful remains', () => {
    expect(deriveConversationTitle('')).toBeNull();
    expect(deriveConversationTitle('   \n\t  ')).toBeNull();
    expect(deriveConversationTitle('!!!')).toBeNull();
    expect(deriveConversationTitle('。。。')).toBeNull();
    expect(deriveConversationTitle('？？')).toBeNull();
    expect(deriveConversationTitle('a')).toBeNull();
    expect(deriveConversationTitle('😀')).toBeNull();
    expect(deriveConversationTitle('请。')).toBeNull();
  });

  it('keeps a two-character title intact', () => {
    expect(deriveConversationTitle('OK')).toBe('OK');
    expect(deriveConversationTitle('绘图')).toBe('绘图');
  });
});
