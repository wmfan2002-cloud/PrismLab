import { useCallback, useState } from 'react';
import { ApiClient, ApiError, asApiError } from '../api';
import { Button, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import SkillEvidence from './SkillEvidence';
import type { ResourceView } from './types';

const ENABLE_UNCONFIRMED = '启用记录尚未核对，请刷新此资源详情。';

export default function SavedSkillReview({ api, resource, connected, onChanged }: { api: ApiClient; resource: ResourceView; connected: boolean; onChanged: (value: ResourceView) => void }) {
  const [busy, setBusy] = useState(false); const [error, setError] = useState('');
  const getText = useCallback(async (file: string) => {
    const result = await api.resourceExtensions().savedSkillFile(resource.resource_id, resource.version, file);
    if (result.resource_id !== resource.resource_id || result.version !== resource.version || result.file !== file) throw new ApiError('skill_identity_mismatch', '技能正文与所选版本不一致，请重新读取。', 409);
    return result.text;
  }, [api, resource.resource_id, resource.version]);
  async function enable() {
    if (!connected || busy) return; setBusy(true); setError('');
    try {
      const value = await api.resourceExtensions().enableImportedSkill(resource.resource_id, resource.version);
      if (value.resource_id !== resource.resource_id || value.version !== resource.version || value.skill_import?.held) { setError(ENABLE_UNCONFIRMED); return; }
      onChanged(value);
    } catch (value) { setError(asApiError(value).message); }
    finally { setBusy(false); }
  }
  if (resource.definition.kind !== 'skill') return null;
  const review = resource.skill_import;
  return <>
    {review?.origin && <section><h3>公开仓库来源</h3><dl className="resource-info-facts"><div><dt>仓库</dt><dd>{review.origin.repository}</dd></div><div><dt>准确提交</dt><dd>{review.origin.commit}</dd></div><div><dt>所选版本</dt><dd>{review.origin.requested_ref}</dd></div><div><dt>技能目录</dt><dd>{review.origin.directory || '仓库根目录'}</dd></div></dl></section>}
    {review?.held && <Notice tone="warning" compact>新导入的 Skill 待核对，启用前不向 Agent 提供。</Notice>}
    <SkillEvidence files={resource.definition.files} findings={review?.findings ?? []} sourceKey={`${resource.resource_id}@${resource.version}`} getText={getText}/>
    {review?.held && <Button busy={busy} variant="primary" disabled={!connected || busy} onClick={() => void enable()}>已核对，启用 v{resource.version}</Button>}
    {error && <ErrorNotice tone="error" compact role="alert" summary={error === ENABLE_UNCONFIRMED ? error : '启用失败，请重试。'} detail={error}/>}
  </>;
}
