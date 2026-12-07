import { ShieldAlert } from 'lucide-react';

/**
 * Pending approval marker. It can only open the existing ApprovalDialog through `onOpenApproval`; there is
 * deliberately no allow/deny control here (approval needs the dialog's fresh preview). An activity with no linked
 * approval carries `approval_id: null`; in that case, or without a handler, it only points to the sidebar's pending list.
 */
export default function ApprovalBadge({ approvalId, onOpenApproval, showLabel = true }: { approvalId: string | null; onOpenApproval?: (approvalId: string) => void; showLabel?: boolean }) {
  return <div className="approval-badge">
    <ShieldAlert size={14} aria-hidden/>{showLabel && <span>等待你批准</span>}
    {approvalId && onOpenApproval ? <button type="button" className="text-button" onClick={() => onOpenApproval(approvalId)}>查看并决定</button>
      : <span className="approval-hint">请在右栏的待批准事项中查看</span>}
  </div>;
}
