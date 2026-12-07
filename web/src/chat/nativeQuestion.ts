import type { NativeQuestion } from './types';

/** Only native evidence closes a request; saving/writing an answer is not processing it. */
export function nativeQuestionStatus(question: { native?: NativeQuestion | null; closed_reason?: string | null }): string | undefined {
  const native = question.native;
  if (!native) return undefined;
  if (native.response_delivery === 'resolved') return '原生请求已结束。';
  if (native.response_delivery === 'reconcile') return '答复投递结果待核对，不会自动重发。请停止并核对原进程。';
  if (question.closed_reason) return question.closed_reason;
  switch (native.response_delivery) {
    case 'pending': return '等待答复；自动模式也不会替你作出选择。';
    case 'saved': return '答复已保存，尚未投递；恢复项目推进并保留授权后，才会继续原生请求。';
    case 'not_queued': return '答复已保存，但未能入队。可以重试原答复。';
    case 'queued': return '答复已入队，等待写入原生请求。';
    case 'written': return '答复已写出，等待原生工具结束。';
  }
}
