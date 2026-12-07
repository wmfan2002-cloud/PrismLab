import { createContext, useContext } from 'react';
import type { EvidenceDraft, EvidenceOwner, MaterialEvidenceRef } from './types';

export type ObservedMaterialMeta = {
  title?: string;
  latestVersion?: string;
};

export type EvidenceContextValue = {
  owner: EvidenceOwner; locked: boolean;
  add: (value: EvidenceDraft) => boolean;
  open: (reference: MaterialEvidenceRef) => void;
  /** Pins in the composer draft that `add` writes to; readers show them as removable chips. */
  drafts?: readonly EvidenceDraft[];
  /** References carried by this conversation's loaded messages, any material version. */
  cited?: readonly MaterialEvidenceRef[];
  /** Removes one draft pin by `evidenceKey`. */
  remove?: (id: string) => void;
  /** Optional known material titles and latest versions keyed by `material_id` for stale-version badges. */
  materialMeta?: Readonly<Record<string, ObservedMaterialMeta>>;
};
export const EvidenceContext = createContext<EvidenceContextValue | null>(null);
export const useEvidenceContext = () => useContext(EvidenceContext);
