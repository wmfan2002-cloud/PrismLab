import { File, FileImage, FileText, Link, Table2 } from 'lucide-react';
import { KIND_LABEL, formatMaterialTime, materialCategoryLabel, materialSourceSummary } from './presentation';
import type { MaterialIndex, MaterialView } from './types';

export function MaterialGlyph({ value, size = 18 }: { value: Pick<MaterialIndex, 'kind' | 'content'>; size?: number }) {
  const Icon = value.kind === 'external_link' ? Link : value.content.preview === 'image' ? FileImage : value.content.media_type === 'text/csv' || value.content.media_type === 'text/tab-separated-values' ? Table2 : value.kind === 'markdown' || value.content.preview === 'text' || value.content.preview === 'pdf' ? FileText : File;
  return <Icon size={size} aria-hidden/>;
}

export default function MaterialRow({ value, selected = false, disabled = false, onClick }: {
  value: MaterialView | MaterialIndex; selected?: boolean; disabled?: boolean; onClick: () => void;
}) {
  const source = materialSourceSummary('shared_source' in value ? value.shared_source : undefined);
  return <button type="button" className={`material-row ${selected ? 'selected' : ''}`} data-material-id={value.material_id} aria-current={selected ? 'true' : undefined} disabled={disabled} onClick={onClick}>
    <span className="material-row-icon"><MaterialGlyph value={value}/></span><span className="material-row-copy"><strong>{value.title}</strong><span className="material-row-meta"><span>{materialCategoryLabel(value.category)} · {KIND_LABEL[value.kind]}</span><span className="material-row-version">v{value.version}</span></span>{source && <small className="material-source-summary">{source}</small>}<small>{formatMaterialTime(value.created_at_ms)}{('has_origin' in value ? value.has_origin : !!value.origin) ? ' · 已关联任务' : ''}</small></span>
  </button>;
}
