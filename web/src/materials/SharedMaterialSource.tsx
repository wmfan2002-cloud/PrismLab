import TechnicalDetails from '../chat/TechnicalDetails';
import type { MaterialView } from './types';

/** Provenance belongs to the source conversation; these IDs must not enter a local task lookup. */
export default function SharedMaterialSource({ source }: { source: NonNullable<MaterialView['shared_source']> }) {
  return <div className="material-shared-source">
    <p><strong>来自「{source.conversation_name}」</strong><span>源版本 v{source.version}</span></p>
    <p>{source.origin ? `原始来源：任务成果 · 要求 r${source.origin.revision}${source.origin.run_id ? ' · 已关联来源运行' : ''}` : '原始来源：未关联具体任务的资料。'}</p>
    <TechnicalDetails values={{ '发布 ID': source.publication_id, '来源项目 ID': source.project_id, '来源对话 ID': source.conversation_id, '来源资料 ID': source.material_id, '来源资料版本': source.version, '来源任务 ID': source.origin?.task_id, '来源运行 ID': source.origin?.run_id, '来源要求修订': source.origin ? String(source.origin.revision) : null }}/>
  </div>;
}
