import type { Message, SummaryReport } from './types';

type ConversationEntry = { kind: 'message'; message: Message } | { kind: 'summary'; report: SummaryReport };

export function conversationEntries(messages: Message[], reports: SummaryReport[] = []): ConversationEntry[] {
  const byTurn = new Map(reports.map(report => [report.turn_id, report]));
  const summaryPositions = new Map<string, string>();
  const entries: { entry: ConversationEntry; sequence: string }[] = [];
  for (const message of messages) {
    const report = message.turn_id ? byTurn.get(message.turn_id) : undefined;
    if (report && message.author === 'coordinator' && message.instance_id === report.coordinator_id && (message.kind === 'text' || message.kind === 'status')) {
      const previous = summaryPositions.get(report.turn_id);
      if (!previous || BigInt(message.sequence) < BigInt(previous)) summaryPositions.set(report.turn_id, message.sequence);
    } else entries.push({ entry: { kind: 'message', message }, sequence: message.sequence });
  }
  for (const report of reports) entries.push({ entry: { kind: 'summary', report }, sequence: summaryPositions.get(report.turn_id) ?? report.sequence });
  return entries.sort((left, right) => BigInt(left.sequence) < BigInt(right.sequence) ? -1 : BigInt(left.sequence) > BigInt(right.sequence) ? 1 : 0).map(item => item.entry);
}
