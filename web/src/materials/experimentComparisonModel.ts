import Papa from 'papaparse';
import { parseResultTable, textPresentation } from './presentation';
import type { MaterialView } from './types';

export const COMPARISON_FIELDS = [
  { key: 'question', label: '问题与假设', missing: '未标注问题或假设栏目' },
  { key: 'conditions', label: '条件与改变的因素', missing: '未标注实验条件栏目' },
  { key: 'method', label: '评估方法与数据', missing: '未标注方法与数据栏目' },
  { key: 'repeats', label: '重复次数与结果口径', missing: '未标注重复次数或结果口径栏目' },
  { key: 'results', label: '指标与结果', missing: '未标注指标或结果栏目' },
  { key: 'units', label: '单位声明', missing: '未在单位栏目或指标表中声明单位' },
  { key: 'conclusion', label: '结论', missing: '未标注结论栏目' },
] as const;
export type ComparisonField = typeof COMPARISON_FIELDS[number]['key'];
export type DeclaredMetric = { name: string; value: string; unit: string | null; statistic: string | null; condition: string | null; location: string };
export type ExperimentRecord = { fields: Record<ComparisonField, string | null>; metrics: DeclaredMetric[]; notes: string[]; tabular: boolean };
export const COMPARISON_TEXT_BYTES = 2 * 1024 * 1024;

const normalize = (value: string) => value.replace(/[*_`]/g, '').trim().toLocaleLowerCase().replace(/[\s：:／/、，,\-–—]/g, '');
const SECTION_NAMES: Record<ComparisonField, string[]> = {
  question: ['要验证的问题', '问题与假设', '研究问题', '问题', '假设', 'question', 'hypothesis'],
  conditions: ['条件与改变的因素', '实验条件与改变的因素', '实验条件与改变因素', '实验条件', '实验设置', '条件', '配置', 'conditions', 'configuration', 'setup', 'experimental setup'],
  method: ['评估方法与数据', '方法与数据', '数据与评估', '评估方法', 'evaluation method and data', 'methods and data', 'evaluation', 'method'],
  repeats: ['重复次数与结果', '实验重复次数与结果', '重复次数与结果口径', '实验重复次数与结果口径', '重复次数与统计口径', '实验重复次数与统计口径', '重复次数', '实验重复次数', '重复与结果', '重复', 'repetitions and results', 'repeats', 'repetitions'],
  results: ['指标与单位', '指标与结果', '指标', '结果', 'metrics and units', 'metrics', 'results'],
  units: ['单位声明', '单位', 'units', 'unit'],
  conclusion: ['结论与局限', '结论', '结论与限制', 'conclusion and limitations', 'conclusion', 'conclusions'],
};
const sectionKey = (title: string) => (Object.keys(SECTION_NAMES) as ComparisonField[]).find(key => SECTION_NAMES[key].some(name => normalize(title) === normalize(name)));
const COLUMN_NAMES = {
  metric: ['指标', '指标名称', 'metric', 'metric name', 'measure'],
  value: ['值', '数值', '结果', 'value', 'score', 'result'],
  unit: ['单位', 'unit', 'units'],
  statistic: ['统计口径', '口径', 'statistic', 'aggregation', 'summary'],
  condition: ['条件', '配置', 'condition', 'configuration'],
} as const;
const UNIT_LITERALS = new Set(['%', '％', 's', 'ms', 'us', 'µs', 'ns', 'min', 'h', '秒', '毫秒', '分钟', '小时', 'b', 'kb', 'kib', 'mb', 'mib', 'gb', 'gib', 'tb', 'tib', 'byte', 'bytes', 'token', 'tokens', '次', '条', '个', 'count', 'usd', 'cny', '元']);

function declaredHeaderUnit(value: string) {
  const explicit = value.match(/^(?:单位|units?)\s*[:：]\s*(.+)$/i);
  if (explicit) return explicit[1].trim() || null;
  const parts = value.toLocaleLowerCase().split('/');
  return parts.every(part => UNIT_LITERALS.has(part.trim())) ? value : null;
}

function column(header: string[], kind: keyof typeof COLUMN_NAMES) {
  const found = header.flatMap((name, index) => COLUMN_NAMES[kind].some(alias => normalize(alias) === normalize(name)) ? [index] : []);
  return found.length === 1 ? found[0] : -1;
}

/** Splits a saved GFM table row without splitting escaped pipes or inline code. */
function pipeCells(line: string) {
  let value = line.trim(); if (value.startsWith('|')) value = value.slice(1);
  if (value.endsWith('|') && !value.endsWith('\\|')) value = value.slice(0, -1);
  const result: string[] = []; let cell = ''; let codeTicks = 0;
  for (let index = 0; index < value.length; index++) {
    const char = value[index];
    if (char === '\\' && index + 1 < value.length) { cell += char + value[++index]; continue; }
    if (char === '`') {
      let ticks = 1; while (value[index + ticks] === '`') ticks++;
      codeTicks = codeTicks === ticks ? 0 : codeTicks || ticks;
      cell += '`'.repeat(ticks); index += ticks - 1; continue;
    }
    if (char === '|' && !codeTicks) { result.push(cell.trim()); cell = ''; } else cell += char;
  }
  result.push(cell.trim()); return result;
}

function metricRows(header: string[], rows: string[][], table: number, firstRow = 1): DeclaredMetric[] {
  const metric = column(header, 'metric'); const value = column(header, 'value'); const unit = column(header, 'unit');
  const statistic = column(header, 'statistic'); const condition = column(header, 'condition');
  if (metric >= 0 && value >= 0) {
    return rows.flatMap((row, index) => row[metric]?.trim() && row[value]?.trim() ? [{
      name: row[metric], value: row[value], unit: unit < 0 ? null : row[unit]?.trim() || null,
      statistic: statistic < 0 ? null : row[statistic]?.trim() || null,
      condition: condition < 0 ? null : row[condition]?.trim() || null, location: `表 ${table} · 数据行 ${firstRow + index}`,
    }] : []);
  }
  // Wide tables declare a metric/unit in the column itself, e.g. Accuracy (%).
  // Other column names remain row context; no unlabelled column is guessed to be a metric.
  const declared = header.flatMap((name, index) => {
    const match = name.trim().match(/^(.+?)\s*(?:\(([^()]+)\)|（([^（）]+)）|\[([^\[\]]+)\])\s*$/);
    const unit = match && declaredHeaderUnit((match[2] ?? match[3] ?? match[4]).trim());
    return match && unit ? [{ index, name: match[1].trim(), unit }] : [];
  });
  return rows.flatMap((row, rowIndex) => declared.flatMap(item => row[item.index]?.trim() ? [{
    name: item.name, unit: item.unit, value: row[item.index], statistic: null,
    condition: header.flatMap((name, index) => !declared.some(candidate => candidate.index === index) && row[index]?.trim() ? [`${name}: ${row[index]}`] : []).join(' · ') || null,
    location: `表 ${table} · 数据行 ${firstRow + rowIndex}`,
  }] : []));
}

/** Extracts declared sections and literal metric cells, keeping the record's own statistical wording. */
export function parseExperimentRecord(text: string, material: MaterialView): ExperimentRecord {
  const fields: ExperimentRecord['fields'] = { question: null, conditions: null, method: null, repeats: null, results: null, units: null, conclusion: null };
  const notes: string[] = []; const metrics: DeclaredMetric[] = [];
  const conditionHeadings: string[] = [];
  const tabular = textPresentation(material) === 'csv';
  if (tabular) {
    const table = parseResultTable(text, material.content.media_type);
    if (table.error) notes.push(table.error);
    if (table.more) notes.push('指标对照仅包含保存表的前 200 个数据行；完整数据可在原版本中阅读或下载。');
    if (table.header.length || table.rows.length) fields.results = Papa.unparse({ fields: table.header, data: table.rows }, { delimiter: material.content.media_type.toLowerCase().startsWith('text/tab-separated-values') ? '\t' : ',' });
    metrics.push(...metricRows(table.header, table.rows, 1));
  } else {
    const lines = text.replace(/\r\n?/g, '\n').split('\n');
    const sections: Partial<Record<ComparisonField, string[]>> = {}; let active: ComparisonField | undefined; let depth = 0;
    let fence: { mark: string; length: number } | null = null; let tableIndex = 0;
    const tableLines = new Set<number>();
    for (let index = 0; index < lines.length; index++) {
      const line = lines[index]; const fenced = line.match(/^\s{0,3}(`{3,}|~{3,})/);
      if (fenced) {
        if (!fence) fence = { mark: fenced[1][0], length: fenced[1].length };
        else if (fence.mark === fenced[1][0] && fenced[1].length >= fence.length) fence = null;
        if (active) sections[active]!.push(line); continue;
      }
      if (fence) { if (active) sections[active]!.push(line); continue; }
      const heading = line.match(/^\s{0,3}(#{1,6})\s+(.+?)\s*#*\s*$/);
      if (heading) {
        const next = sectionKey(heading[2]);
        if (next) {
          active = next; depth = heading[1].length; (sections[next] ??= []).push('');
          if (next === 'conditions') conditionHeadings.push(heading[2]);
        }
        else if (active && heading[1].length > depth) sections[active]!.push(line);
        else active = undefined;
      } else {
        if (active) sections[active]!.push(line);
        // Also accept an explicitly named single-line field such as 条件：seed=7.
        const field = line.match(/^\s*(?:[-*]\s+)?([^：:]+)[：:]\s*(.+)$/);
        const named = field && sectionKey(field[1]);
        if (!active && named) (sections[named] ??= []).push(field![2]);
      }
      if (tableLines.has(index) || !line.includes('|') || index + 1 >= lines.length) continue;
      const header = pipeCells(line); const separator = pipeCells(lines[index + 1]);
      if (header.length < 2 || separator.length !== header.length || !separator.every(cell => /^:?-{3,}:?$/.test(cell))) continue;
      const rows: string[][] = []; let rowIndex = index + 2;
      while (rowIndex < lines.length && lines[rowIndex].trim() && lines[rowIndex].includes('|')) {
        const row = pipeCells(lines[rowIndex]); if (row.length !== header.length) break;
        rows.push(row); tableLines.add(rowIndex); rowIndex++;
      }
      tableLines.add(index + 1); tableIndex++;
      metrics.push(...metricRows(header, rows, tableIndex));
    }
    for (const key of Object.keys(fields) as ComparisonField[]) fields[key] = sections[key]?.join('\n').trim() || null;
  }
  if (!fields.results && metrics.length) fields.results = metrics.map(metric => `${metric.name}: ${metric.value}${metric.unit ? ` [${metric.unit}]` : ''}${metric.statistic ? ` · ${metric.statistic}` : ''}${metric.condition ? ` · ${metric.condition}` : ''}`).join('\n');
  if (!fields.units) fields.units = [...new Set(metrics.filter(metric => metric.unit).map(metric => `${metric.name}: ${metric.unit}`))].join('\n') || null;
  const recordConditions = fields.conditions
    ? `### ${conditionHeadings.length ? [...new Set(conditionHeadings)].join('／') : '记录中的条件'}\n\n${fields.conditions}` : null;
  const rowConditions = metrics.filter(metric => metric.condition)
    .map(metric => `${metric.name} · ${metric.location}\n\n${metric.condition}`).join('\n\n');
  // Section-wide method/setup and metric-row conditions are distinct sources;
  // neither replaces the other, and each row keeps its metric and source position.
  fields.conditions = [recordConditions, rowConditions ? `### 指标表逐行条件\n\n${rowConditions}` : null]
    .filter((value): value is string => value !== null).join('\n\n') || null;
  if (metrics.some(metric => !metric.unit)) notes.push('部分指标表行未单独声明单位，比较保留其数值原文与单位栏目。');
  return { fields, metrics, notes, tabular };
}

export function comparableSnapshot(material: MaterialView) { return material.kind === 'markdown' || material.kind === 'workspace_file' && material.content.preview === 'text'; }

export function comparisonDifference(values: Array<string | null | undefined>): 'reading' | 'missing' | 'same' | 'different' {
  if (values.some(value => value === undefined)) return 'reading';
  if (values.some(value => value === null)) return 'missing';
  return values.every(value => value === values[0]) ? 'same' : 'different';
}
