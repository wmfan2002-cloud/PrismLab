import type {
  IndependentReviewRequestResult, IndependentReviewRequestWrite,
  IndependentReviewSettingResult, IndependentReviewSettingWrite, IndependentReviews,
} from './IndependentReviewTypes';

type Send = <T>(path: string, body: unknown, method: 'GET' | 'POST') => Promise<T>;

/** Uses the ApiClient's immutable Project/Conversation scope and authenticated transport. */
export class IndependentReviewApi {
  constructor(private readonly send: Send) {}
  read(taskId: string, after?: string | null) {
    return this.send<IndependentReviews>(`${path(taskId)}${after ? `?after=${encodeURIComponent(after)}` : ''}`, undefined, 'GET');
  }
  settings(taskId: string, body: IndependentReviewSettingWrite) {
    return this.send<IndependentReviewSettingResult>(`${path(taskId)}/settings`, body, 'POST');
  }
  request(taskId: string, body: IndependentReviewRequestWrite) {
    return this.send<IndependentReviewRequestResult>(`${path(taskId)}/requests`, body, 'POST');
  }
}

function path(taskId: string) { return `/tasks/${encodeURIComponent(taskId)}/independent-review`; }
