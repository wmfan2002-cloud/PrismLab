import { useEffect, useRef, useState } from 'react';
import StaticSvg from '../files/StaticSvg';
import { Button, Notice, errorDetail } from '../ui';
import MessageActions from './MessageActions';

let serial = Promise.resolve();
let sequence = 0;

/** A refusal written for the reader; any other failure is the renderer's raw text and goes to the details. */
class DiagramRefusal extends Error {}

/** A lazy local renderer. Untrusted diagrams cannot supply configuration or activate callbacks. */
export default function MermaidDiagram({ source }: { source: string }) {
  const [rendered, setRendered] = useState<{ source: string; svg: string } | null>(null);
  const [error, setError] = useState<{ summary: string; detail?: string } | null>(null); const [showSource, setShowSource] = useState(false); const [retry, setRetry] = useState(0);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true; let current = true; setError(null);
    const render = async () => {
      if (!current) return;
      if (/%%\s*\{|^\s*---(?:\s|$)/m.test(source)) throw new DiagramRefusal('图表含有初始化配置，请移除配置段后预览。');
      if (/\bimg\s*:|<img\b|!\[/i.test(source) || /^\s*(?:classDef|style)\b[^\r\n]*(?:url\s*\(|\\|@)/im.test(source)) throw new DiagramRefusal('图表含有图片加载或外部样式引用，请改为本地文字与图形后预览。');
      if (source.length > 50000) throw new DiagramRefusal('图表超过预览长度，源文本仍可阅读和复制。');
      const { default: mermaid } = await import('mermaid');
      const dark = document.documentElement.dataset.theme === 'dark';
      mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', suppressErrorRendering: true, htmlLabels: false, flowchart: { htmlLabels: false }, theme: dark ? 'dark' : 'neutral', fontFamily: 'Segoe UI, system-ui, sans-serif', maxTextSize: 50000, secure: ['securityLevel', 'startOnLoad', 'htmlLabels', 'flowchart', 'theme', 'themeCSS', 'fontFamily', 'maxTextSize'] });
      const { svg } = await mermaid.render(`prismlab-mermaid-${++sequence}`, source);
      if (current) setRendered({ source, svg });
    };
    const pending = serial.then(render); serial = pending.catch(() => undefined);
    void pending.catch(failed => { if (current) setError(failed instanceof DiagramRefusal ? { summary: failed.message } : { summary: '图表绘制失败，请检查语法。', detail: errorDetail(failed) }); });
    return () => { current = false; mounted.current = false; };
  }, [source, retry]);
  useEffect(() => {
    const observer = new MutationObserver(() => { if (mounted.current) setRetry(value => value + 1); });
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] }); return () => observer.disconnect();
  }, []);
  return <section className="message-diagram" aria-label="Mermaid 图表"><header><span>Mermaid</span><Button size="sm" variant="quiet" onClick={() => setShowSource(value => !value)}>{showSource ? '查看图表' : '查看源文本'}</Button><MessageActions text={source} label="复制图表源文本"/></header>
    {error && <Notice compact tone="warning" detail={error.detail}>{error.summary}</Notice>}
    {showSource || error ? <pre tabIndex={0}><code>{source}</code></pre> : rendered?.source === source ? <StaticSvg source={rendered.svg} title="Mermaid 图表"/> : <p role="status" className="choice-help">正在绘制图表…</p>}
  </section>;
}
