/**
 * A refused API request, with the backend's stable error category when it
 * sent one and the answer itself, for a refusal that carries more than text.
 */
export class ApiRequestError extends Error {
  readonly code: string | undefined;
  readonly body?: unknown;

  constructor(message: string, code?: string, body?: unknown) {
    super(message);
    this.name = 'ApiRequestError';
    this.code = code;
    this.body = body;
  }
}
