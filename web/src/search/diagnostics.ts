import type { ApiClient } from '../api';

/** Download the server's allowlisted diagnostic document, never the current UI state or connection token. */
export async function downloadProjectDiagnostics(api: ApiClient, projectId: string) {
  const data = await api.projectDiagnostics(projectId);
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json;charset=utf-8' });
  const url = URL.createObjectURL(blob); const anchor = document.createElement('a');
  anchor.href = url; anchor.download = `prismlab-diagnostics-${new Date().toISOString().slice(0, 10)}.json`;
  document.body.append(anchor); anchor.click(); anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 4000);
}
