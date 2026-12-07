import { useMemo, useState } from 'react';
import DOMPurify from 'dompurify';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { Button, EmptyState, Notice } from '../ui';
import RichMarkdown from '../chat/RichMarkdown';
import MessageActions from '../chat/MessageActions';
import StaticSvg from './StaticSvg';

type NotebookCell = { cell_type: string; source: unknown; execution_count?: number | null; outputs?: unknown[] };
const CELLS_PER_PAGE = 20;
const TEXT_LIMIT = 128 * 1024;
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
const textOf = (value: unknown) => typeof value === 'string' ? value : Array.isArray(value) && value.every(item => typeof item === 'string') ? value.join('') : '';

/** A Notebook reader renders only saved cells and saved output. It has no kernel, terminal or execution endpoint. */
export default function StaticNotebook({ text, title }: { text: string; title: string }) {
  const [page, setPage] = useState(0);
  const parsed = useMemo(() => {
    try {
      const value: unknown = JSON.parse(text);
      if (!object(value) || !Array.isArray(value.cells) || !value.cells.every(cell => object(cell) && typeof cell.cell_type === 'string')) return { error: 'Notebook 没有可读取的单元。', cells: [] as NotebookCell[] };
      return { error: '', cells: value.cells as NotebookCell[] };
    } catch { return { error: 'Notebook 解析失败，请切到源码或下载查看。', cells: [] as NotebookCell[] }; }
  }, [text]);
  if (parsed.error) return <Notice compact tone="warning">{parsed.error}</Notice>;
  if (!parsed.cells.length) return <EmptyState compact>Notebook 还没有单元。</EmptyState>;
  const pages = Math.ceil(parsed.cells.length / CELLS_PER_PAGE); const selected = Math.min(page, pages - 1);
  return <section className="static-notebook" aria-label={`${title} Notebook`}><div className="notebook-summary"><span>{parsed.cells.length} 个单元</span><span>{selected + 1} / {pages}</span></div>
    {parsed.cells.slice(selected * CELLS_PER_PAGE, (selected + 1) * CELLS_PER_PAGE).map((cell, index) => <NotebookCellView key={selected * CELLS_PER_PAGE + index} cell={cell} number={selected * CELLS_PER_PAGE + index + 1}/>)}
    {pages > 1 && <div className="workspace-file-pages"><Button size="sm" variant="quiet" icon={<ChevronLeft size={14} strokeWidth={1.75}/>} disabled={selected === 0} onClick={() => setPage(selected - 1)}>上一组单元</Button><Button size="sm" variant="quiet" icon={<ChevronRight size={14} strokeWidth={1.75}/>} disabled={selected >= pages - 1} onClick={() => setPage(selected + 1)}>下一组单元</Button></div>}
  </section>;
}
function NotebookCellView({ cell, number }: { cell: NotebookCell; number: number }) {
  const source = textOf(cell.source); const displayed = source.slice(0, TEXT_LIMIT);
  return <article className={`notebook-cell ${cell.cell_type}`}><header><span>单元 {number}{cell.cell_type === 'code' && typeof cell.execution_count === 'number' ? ` · [${cell.execution_count}]` : ''}</span><MessageActions text={source} label={`复制第 ${number} 单元`}/></header>
    {cell.cell_type === 'markdown' ? <div className="material-markdown"><RichMarkdown text={displayed}/></div> : <pre tabIndex={0}><code>{displayed || '（空单元）'}</code></pre>}
    {source.length > TEXT_LIMIT && <p className="choice-help">长单元只显示了开头部分。</p>}
    {cell.cell_type === 'code' && Array.isArray(cell.outputs) && cell.outputs.slice(0, 20).map((output, index) => <NotebookOutput key={index} output={output}/>)}
    {Array.isArray(cell.outputs) && cell.outputs.length > 20 && <p className="choice-help">另有 {cell.outputs.length - 20} 项输出，见源码。</p>}
  </article>;
}
function NotebookOutput({ output }: { output: unknown }) {
  if (!object(output)) return null;
  if (output.output_type === 'stream') return <NotebookTextOutput text={textOf(output.text)}/>;
  if (output.output_type === 'error') return <Notice tone="error" compact><strong>{textOf(output.ename)}{output.evalue ? `：${textOf(output.evalue)}` : ''}</strong>{Array.isArray(output.traceback) && <NotebookTextOutput text={textOf(output.traceback).replace(/\u001b\[[0-9;]*m/g, '')}/>}</Notice>;
  const data = object(output.data) ? output.data : null;
  if (!data) return null;
  const html = textOf(data['text/html']);
  const table = html ? tableFromHtml(html.slice(0, TEXT_LIMIT)) : null;
  if (table) return <div className="material-table-scroll notebook-output" tabIndex={0} role="region" aria-label="Notebook 保存的数据表"><table>{table.caption && <caption>{table.caption}</caption>}<tbody>{table.rows.map((row, index) => <tr key={index}>{row.map((cell, column) => cell.header ? <th key={column} scope={index === 0 ? 'col' : 'row'}>{cell.text}</th> : <td key={column}>{cell.text}</td>)}</tr>)}</tbody></table>{(table.truncated || html.length > TEXT_LIMIT) && <p className="choice-help">只显示了表格开头（最多 200 行、60 列）。</p>}</div>;
  const svg = textOf(data['image/svg+xml']); if (svg) return <StaticSvg source={svg} title="Notebook 保存的 SVG 输出"/>;
  for (const mime of ['image/png', 'image/jpeg']) {
    const base64 = textOf(data[mime]);
    if (base64 && /^[A-Za-z0-9+/=\r\n]+$/.test(base64)) return base64.length <= 8 * 1024 * 1024 ? <figure className="material-image notebook-output"><img src={`data:${mime};base64,${base64.replace(/\s/g, '')}`} alt="Notebook 保存的图像输出"/></figure> : <p className="choice-help">图像输出过大，请下载后查看。</p>;
  }
  const markdown = textOf(data['text/markdown']); if (markdown) return <><div className="notebook-output material-markdown"><RichMarkdown text={markdown.slice(0, TEXT_LIMIT)}/></div>{markdown.length > TEXT_LIMIT && <OutputTruncated/>}</>;
  const plain = textOf(data['text/plain']);
  if (plain) return <NotebookTextOutput text={plain}/>;
  if (html) return <details className="technical-details"><summary>HTML 源码</summary><NotebookTextOutput text={html}/></details>;
  return <p className="choice-help">保存的输出类型：{Object.keys(data).join('、')}</p>;
}
function OutputTruncated() { return <p className="choice-help">只显示了开头部分。</p>; }
function NotebookTextOutput({ text }: { text: string }) { return <><pre className="notebook-output" tabIndex={0}>{text.slice(0, TEXT_LIMIT)}</pre>{text.length > TEXT_LIMIT && <OutputTruncated/>}</>; }
function tableFromHtml(html: string) {
  const safe = DOMPurify.sanitize(html, { ALLOWED_TAGS: ['table', 'caption', 'thead', 'tbody', 'tfoot', 'tr', 'th', 'td'], ALLOWED_ATTR: [], ALLOW_DATA_ATTR: false });
  const table = new DOMParser().parseFromString(safe, 'text/html').querySelector('table');
  if (!table) return null;
  const rows = [...table.rows];
  return { caption: table.caption?.textContent, truncated: rows.length > 200 || rows.some(row => row.cells.length > 60), rows: rows.slice(0, 200).map(row => [...row.cells].slice(0, 60).map(cell => ({ text: cell.textContent ?? '', header: cell.tagName === 'TH' }))) };
}
