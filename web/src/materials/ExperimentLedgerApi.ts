import type { MaterialView } from './types';
import type { ExperimentLedgerList, ExperimentLedgerProposal, ExperimentLedgerPropose, ExperimentLedgerView } from './ExperimentLedgerTypes';

type Send = <T>(path: string, body: unknown, method: 'GET' | 'POST') => Promise<T>;

/** ApiClient supplies authentication and the selected conversation's transport. */
export class ExperimentLedgerApi {
  constructor(private readonly send: Send) {}
  list() { return this.send<ExperimentLedgerList>('/experiment-ledgers', undefined, 'GET'); }
  read(materialId: string, version?: string, after?: string) {
    const query = new URLSearchParams(); if (version) query.set('version', version); if (after) query.set('after', after);
    return this.send<ExperimentLedgerView>(`/experiment-ledgers/${encodeURIComponent(materialId)}${query.size ? `?${query}` : ''}`, undefined, 'GET');
  }
  create(body: { command_id: string; material_id: string; title: string }) { return this.send<MaterialView>('/experiment-ledgers', body, 'POST'); }
  propose(body: ExperimentLedgerPropose & { command_id: string }) { return this.send<ExperimentLedgerProposal>('/experiment-ledger-proposals', body, 'POST'); }
  accept(body: { command_id: string; proposal_id: string; expected_version: string; change_note: string }) { return this.send<MaterialView>('/experiment-ledger-adoptions', body, 'POST'); }
  decline(body: { command_id: string; proposal_id: string; change_note: string }) { return this.send<ExperimentLedgerProposal>('/experiment-ledger-declines', body, 'POST'); }
  resume(commandId: string) { return this.send<MaterialView>('/experiment-ledger-resume', { command_id: commandId }, 'POST'); }
}
