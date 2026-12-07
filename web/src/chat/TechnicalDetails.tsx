import { useEffect, useRef, useState } from 'react';
import { Check, Copy } from 'lucide-react';

/** Exact identifiers remain available for diagnosis, not in the default reading or accessible name. */
export default function TechnicalDetails({ values, label = '技术详情' }: { values: Record<string, string | null | undefined>; label?: string }) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const copyTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
        copyTimerRef.current = null;
      }
    };
  }, []);

  const entries = Object.entries(values).filter((entry): entry is [string, string] => !!entry[1]);
  if (!entries.length) return null;

  async function copyValue(itemLabel: string, value: string) {
    try {
      await navigator.clipboard?.writeText(value);
      if (!mountedRef.current) return;
      setCopiedKey(itemLabel);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopiedKey(current => (current === itemLabel ? null : current));
      }, 1600);
    } catch {
      /* Clipboard permission unavailable; text remains directly selectable. */
    }
  }

  return (
    <details className="technical-details">
      <summary>{label}</summary>
      <dl className="fact-list">
        {entries.map(([itemLabel, value]) => {
          const copied = copiedKey === itemLabel;
          return (
            <div key={itemLabel}>
              <dt>{itemLabel}</dt>
              <dd className="technical-detail-value">
                <code title={value}>{value}</code>
                <button
                  type="button"
                  className="technical-detail-copy"
                  aria-label={`复制${itemLabel}`}
                  title={copied ? '已复制' : `复制${itemLabel}`}
                  onClick={() => void copyValue(itemLabel, value)}
                >
                  {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                </button>
              </dd>
            </div>
          );
        })}
      </dl>
    </details>
  );
}
