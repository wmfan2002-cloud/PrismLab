export type InstalledAgentVersion = {
  version: string | null;
  source?: 'package_metadata' | 'command';
  note?: string;
};

export function versionSourceLabel(source: InstalledAgentVersion['source']) {
  return source === 'command' ? '命令读取' : source === 'package_metadata' ? '包元数据' : '';
}

/** File metadata and saved version reads describe an installation; runtime tests remain a separate catalog fact. */
export default function AgentVersionEvidence({ installed, installedEmpty, testedVersions }: {
  installed: readonly InstalledAgentVersion[]; installedEmpty: string; testedVersions?: readonly string[] | null;
}) {
  const installation = [...new Set(installed.map(item => {
    if (!item.version) return item.note ?? '版本未读取';
    const details = [versionSourceLabel(item.source), item.note].filter(Boolean);
    return `${item.version}${details.length ? `（${details.join('；')}）` : ''}`;
  }))];
  const tested = testedVersions == null ? null : [...new Set(testedVersions)].sort();
  return <dl className="agent-version-evidence" aria-label="安装版本与实测版本">
    <div><dt>安装版本</dt><dd>{installation.length ? installation.join('；') : installedEmpty}</dd></div>
    <div><dt>实测版本</dt><dd>{tested === null ? '记录待读取' : tested.length ? tested.join('、') : '暂无实测记录'}</dd></div>
  </dl>;
}
