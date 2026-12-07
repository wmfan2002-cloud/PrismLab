import { afterEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { EvidenceContext } from './context';
import { clearObservedMaterialMeta, observeMaterialMeta } from './readerEvidence';
import MessageEvidence, {
  CitedAnswerGroup,
  MessageInlineCitationText,
  hasInlineCitations,
  parseInlineCitations,
} from './MessageEvidence';
import { evidenceKey, type MaterialEvidenceRef } from './types';

const owner = { project_id: 'p-cite', conversation_id: 'c-cite' };

function textRef(id: string, start: string, end: string, version = '1'): MaterialEvidenceRef {
  return {
    owner,
    material: { material_id: id, version },
    content_digest: 'a'.repeat(64),
    integrity_origin: 'authoritative_inline_record',
    location: { kind: 'text_span', start_byte: start, end_byte: end },
  };
}

function pdfRef(id: string, page: number, version = '1'): MaterialEvidenceRef {
  return {
    owner,
    material: { material_id: id, version },
    content_digest: 'b'.repeat(64),
    integrity_origin: 'captured_file',
    location: {
      kind: 'pdf_page_text',
      page,
      extractor_id: 'pdf-extract@0.12.1+lopdf@0.42.0',
      configuration_id: 'prismlab-pdf-v1-strict',
      text_digest: 'c'.repeat(64),
      start_byte: '0',
      end_byte: '20',
      bbox: { x: 0.1, y: 0.2, width: 0.4, height: 0.25 },
    },
  };
}

describe('cited-answer MessageEvidence & MessageInlineCitationText', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    clearObservedMaterialMeta();
  });

  it('filters out-of-range and hallucinated citations cleanly without rendering broken buttons', () => {
    const refs = [textRef('mat-1', '0', '10')];
    const text = '实验结论成立 [cite:1]，虚假角标 [cite:99] 与零号 [cite:0] 不应渲染为按钮 [cite:unknown#p5]。';

    expect(hasInlineCitations(text, refs)).toBe(true);
    expect(hasInlineCitations('只包含幻觉角标 [cite:99] 的文本。', refs)).toBe(false);

    const parsed = parseInlineCitations(text, refs);
    expect(parsed.filter(seg => seg.kind === 'citation')).toHaveLength(1);

    const { container } = render(
      <EvidenceContext.Provider value={{ owner, locked: false, add: vi.fn(), open: vi.fn() }}>
        <MessageInlineCitationText
          text={text}
          evidenceRefs={refs}
          materialMeta={{ 'mat-1': { title: '消融笔记', latestVersion: '1' } }}
        />
      </EvidenceContext.Provider>,
    );

    expect(container.querySelectorAll('button.inline-evidence-cite')).toHaveLength(1);
    expect(screen.getByText(/虚假角标 \[cite:99\] 与零号 \[cite:0\]/)).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('groups inline citations with preceding word/character to prevent orphan wrapping', () => {
    const refs = [textRef('mat-en', '0', '10'), pdfRef('paper-cn', 3)];
    const text = 'Model accuracy reaches 94% [cite:1]. 中文结论同样成立 [cite:2]。';

    const { container } = render(
      <EvidenceContext.Provider value={{ owner, locked: false, add: vi.fn(), open: vi.fn() }}>
        <MessageInlineCitationText
          text={text}
          evidenceRefs={refs}
          materialMeta={{
            'mat-en': { title: 'Benchmark Log', latestVersion: '1' },
            'paper-cn': { title: '综述论文', latestVersion: '1' },
          }}
        />
      </EvidenceContext.Provider>,
    );

    const anchors = Array.from(container.querySelectorAll<HTMLElement>('.inline-evidence-cite-anchor'));
    expect(anchors).toHaveLength(2);
    expect(anchors[0].textContent).toContain('94% ');
    expect(within(anchors[0]).getByRole('button', { name: /Benchmark Log/ })).toBeInTheDocument();
    expect(anchors[1].textContent).toContain('立 ');
    expect(within(anchors[1]).getByRole('button', { name: /综述论文/ })).toBeInTheDocument();
  });

  it('links inline citations, clauses, and bottom evidence chips bidirectionally on hover and focus', () => {
    const ref1 = pdfRef('paper-a', 2, '1');
    const ref2 = textRef('note-b', '10', '40', '2');
    const sharedRefs = [ref1, ref2];
    const open = vi.fn();

    observeMaterialMeta(owner, 'paper-a', { title: '主实验论文', latestVersion: '1' });
    observeMaterialMeta(owner, 'note-b', { title: '复现记录', latestVersion: '2' });

    const { container } = render(
      <EvidenceContext.Provider value={{ owner, locked: false, add: vi.fn(), open }}>
        <div>
          <MessageInlineCitationText
            text="首句背景无角标。方法一提升显著 [cite:1]。方法二波动较大 [cite:2]。方法一在长文仍稳健 [cite:1]。"
            evidenceRefs={sharedRefs}
          />
          <MessageEvidence values={sharedRefs} />
        </div>
      </EvidenceContext.Provider>,
    );

    const clauses = Array.from(container.querySelectorAll<HTMLElement>('.inline-evidence-clause'));
    expect(clauses).toHaveLength(4);

    const inlineCites = Array.from(container.querySelectorAll<HTMLButtonElement>('button.inline-evidence-cite'));
    expect(inlineCites).toHaveLength(3);
    const inlineRef1A = inlineCites[0];
    const inlineRef2 = inlineCites[1];
    const inlineRef1B = inlineCites[2];

    const evidenceRegion = screen.getByLabelText('消息引用的资料');
    const chip1Wrap = evidenceRegion.querySelector(`[data-citation-key="${CSS.escape(evidenceKey(ref1))}"]`) as HTMLElement;
    const chip2Btn = evidenceRegion.querySelector(`[data-citation-key="${CSS.escape(evidenceKey(ref2))}"]`) as HTMLButtonElement;

    // 1. Hovering inline [cite:1] highlights BOTH clauses citing ref1, all [cite:1] buttons, and bottom PDF chip 1 while dimming ref2.
    fireEvent.mouseEnter(inlineRef1A);
    expect(clauses[0]).not.toHaveAttribute('data-citation-active');
    expect(clauses[1]).toHaveAttribute('data-citation-active', 'true');
    expect(clauses[2]).toHaveAttribute('data-citation-dimmed', 'true');
    expect(clauses[3]).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef1A).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef1B).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef2).toHaveAttribute('data-citation-dimmed', 'true');
    expect(chip1Wrap).toHaveAttribute('data-citation-active', 'true');
    expect(chip2Btn).toHaveAttribute('data-citation-dimmed', 'true');

    fireEvent.mouseLeave(inlineRef1A);
    expect(clauses[1]).not.toHaveAttribute('data-citation-active');
    expect(chip1Wrap).not.toHaveAttribute('data-citation-active');
    expect(chip2Btn).not.toHaveAttribute('data-citation-dimmed');

    // 2. Focusing bottom chip 2 highlights matching inline [cite:2] and its clause, and dims unrelated ref1 items.
    fireEvent.focus(chip2Btn);
    expect(chip2Btn).toHaveAttribute('data-citation-active', 'true');
    expect(chip1Wrap).toHaveAttribute('data-citation-dimmed', 'true');
    expect(inlineRef2).toHaveAttribute('data-citation-active', 'true');
    expect(clauses[2]).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef1A).toHaveAttribute('data-citation-dimmed', 'true');
    expect(inlineRef1B).toHaveAttribute('data-citation-dimmed', 'true');

    fireEvent.blur(chip2Btn);
    expect(chip2Btn).not.toHaveAttribute('data-citation-active');
    expect(inlineRef2).not.toHaveAttribute('data-citation-active');
    expect(clauses[2]).not.toHaveAttribute('data-citation-active');

    // 3. Hovering PDF chip wrapper highlights every inline [cite:1] pointing to it.
    fireEvent.mouseEnter(chip1Wrap);
    expect(chip1Wrap).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef1A).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef1B).toHaveAttribute('data-citation-active', 'true');
    expect(clauses[1]).toHaveAttribute('data-citation-active', 'true');
    expect(clauses[3]).toHaveAttribute('data-citation-active', 'true');
    expect(inlineRef2).toHaveAttribute('data-citation-dimmed', 'true');

    expect(container.querySelector('[style]')).toBeNull();
  });

  it('supports CitedAnswerGroup isolation even across separate array instances', () => {
    const refA = textRef('mat-x', '0', '5');
    const refB = textRef('mat-y', '5', '12');

    const { container } = render(
      <EvidenceContext.Provider value={{ owner, locked: false, add: vi.fn(), open: vi.fn() }}>
        <div>
          <CitedAnswerGroup>
            <div data-testid="group-one">
              <MessageInlineCitationText
                text="第一组结论成立 [cite:1]。"
                evidenceRefs={[refA, refB]}
                materialMeta={{ 'mat-x': { title: '材料 X', latestVersion: '1' } }}
              />
              <MessageEvidence
                values={[refA, refB]}
                materialMeta={{ 'mat-x': { title: '材料 X', latestVersion: '1' } }}
              />
            </div>
          </CitedAnswerGroup>
          <CitedAnswerGroup>
            <div data-testid="group-two">
              <MessageInlineCitationText
                text="第二组引用相同材料 [cite:1]。"
                evidenceRefs={[refA]}
                materialMeta={{ 'mat-x': { title: '材料 X', latestVersion: '1' } }}
              />
              <MessageEvidence
                values={[refA]}
                materialMeta={{ 'mat-x': { title: '材料 X', latestVersion: '1' } }}
              />
            </div>
          </CitedAnswerGroup>
        </div>
      </EvidenceContext.Provider>,
    );

    const groupOne = screen.getByTestId('group-one');
    const groupTwo = screen.getByTestId('group-two');

    const citeOne = within(groupOne).getByRole('button', { name: '材料 X v1' });
    const chipsOne = within(groupOne).getByLabelText('消息引用的资料');
    const chipOneA = within(chipsOne).getAllByRole('button')[0];
    const chipOneB = within(chipsOne).getAllByRole('button')[1];
    const citeTwo = within(groupTwo).getByRole('button', { name: '材料 X v1' });
    const chipsTwo = within(groupTwo).getByLabelText('消息引用的资料');
    const chipTwo = within(chipsTwo).getByRole('button', { name: /材料 X · v1/ });

    fireEvent.mouseEnter(citeOne);
    expect(chipOneA).toHaveAttribute('data-citation-active', 'true');
    expect(chipOneB).toHaveAttribute('data-citation-dimmed', 'true');
    expect(citeTwo).not.toHaveAttribute('data-citation-active');
    expect(chipTwo).not.toHaveAttribute('data-citation-active');
    expect(container.querySelector('[style]')).toBeNull();
  });
});
