// Load remark-parse's unified.Data extension fields without adding a runtime import.
import type {} from 'remark-parse';
import type { InlineMath } from 'mdast-util-math';
import type { Extension as FromMarkdownExtension } from 'mdast-util-from-markdown';
import type { Extension as SyntaxExtension, State, Tokenizer } from 'micromark-util-types';
import type { Plugin } from 'unified';

declare module 'micromark-util-types' {
  interface TokenTypeMap {
    prismLatexMath: 'prismLatexMath';
    prismLatexMathMarker: 'prismLatexMathMarker';
    prismLatexMathData: 'prismLatexMathData';
  }
}

/** Recognize paired LaTeX delimiters before CommonMark turns \( and \[ into ordinary punctuation. */
const tokenizeLatexMath: Tokenizer = function (effects, ok, nok) {
  let closing = 0;
  const start: State = code => {
    effects.enter('prismLatexMath');
    effects.enter('prismLatexMathMarker');
    effects.consume(code);
    return opening;
  };
  const opening: State = code => {
    if (code !== 40 && code !== 91) return nok(code);
    closing = code === 40 ? 41 : 93;
    effects.consume(code);
    effects.exit('prismLatexMathMarker');
    return between;
  };
  const between: State = code => {
    if (code === null) return nok(code);
    // Subtokenization maps linked paragraph lines through individual line-ending events.
    // No leaf token may consume several lines as one break.
    if (code < -2) {
      effects.enter('lineEnding');
      effects.consume(code);
      effects.exit('lineEnding');
      return between;
    }
    return code === 92 ? effects.attempt({ tokenize: closingMarker, partial: true }, closed, dataStart)(code) : dataStart(code);
  };
  const dataStart: State = code => {
    effects.enter('prismLatexMathData');
    effects.consume(code);
    return code === 92 ? afterSlash : content;
  };
  const content: State = code => {
    if (code === null || code < -2 || code === 92) {
      effects.exit('prismLatexMathData');
      return between(code);
    }
    effects.consume(code);
    return content;
  };
  const afterSlash: State = code => {
    // A doubled backslash belongs to the formula; its second slash cannot open a closing delimiter.
    if (code === null || code < -2) {
      effects.exit('prismLatexMathData');
      return between(code);
    }
    effects.consume(code);
    return content;
  };
  const closed: State = code => {
    effects.exit('prismLatexMath');
    return ok(code);
  };
  const closingMarker: Tokenizer = function (closeEffects, closeOk, closeNok) {
    const slash: State = code => {
      closeEffects.enter('prismLatexMathMarker');
      closeEffects.consume(code);
      return bracket;
    };
    const bracket: State = code => {
      if (code !== closing) return closeNok(code);
      closeEffects.consume(code);
      closeEffects.exit('prismLatexMathMarker');
      return closeOk;
    };
    return slash;
  };
  return start;
};

const syntax: SyntaxExtension = { text: { 92: { name: 'prismLatexMath', tokenize: tokenizeLatexMath } } };
const fromMarkdown: FromMarkdownExtension = {
  enter: {
    prismLatexMath(token) {
      const node: InlineMath = {
        type: 'inlineMath', value: '',
        data: {
          hName: 'code', hProperties: { className: [this.sliceSerialize(token)[1] === '[' ? 'math-display' : 'math-inline'] },
          hChildren: [],
        },
      };
      this.enter(node, token);
      this.buffer();
    },
  },
  exit: {
    prismLatexMathData(token) {
      this.config.enter.data.call(this, token);
      this.config.exit.data.call(this, token);
    },
    prismLatexMath(token) {
      const value = this.resume();
      const node = this.stack[this.stack.length - 1] as InlineMath;
      this.exit(token);
      node.value = value;
      node.data = { ...node.data, hChildren: [{ type: 'text', value }] };
    },
  },
};

/** Text syntax leaves code, link destinations and the saved source untouched; KaTeX keeps the shared safety options. */
const remarkLatexMath: Plugin = function () {
  const data = this.data();
  (data.micromarkExtensions ??= []).push(syntax);
  (data.fromMarkdownExtensions ??= []).push(fromMarkdown);
};

export default remarkLatexMath;
