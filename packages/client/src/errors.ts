/** The shape of every problem Harbor answers with (`application/problem+json`). */
export type Problem = { type: string; status: number; detail: string; field?: string | null };

/** A request that did not work. `detail` is in words a member can act on, and `type` is for a program. */
export class HarborError extends Error {
  /** What went wrong, such as `not_found`, `too_many` or `offline`. */
  readonly type: string;
  /** The HTTP status, or 0 when no answer came. */
  readonly status: number;
  readonly detail: string;
  /** The field of what you sent that is not right. */
  readonly field: string | null;
  /** Seconds to wait before trying again. */
  readonly retryAfter: number | null;

  constructor(problem: Partial<Problem>, retryAfter: number | null = null) {
    const detail = problem.detail || "Something went wrong. Try again.";
    super(detail);
    this.name = "HarborError";
    this.type = problem.type || "unknown";
    this.status = problem.status ?? 0;
    this.detail = detail;
    this.field = problem.field ?? null;
    this.retryAfter = retryAfter;
  }
}

/** Reads the problem out of an answer that is not a good one. */
export function problemIn(body: unknown, response: Response): HarborError {
  const wait = Number(response.headers.get("retry-after"));
  const problem = typeof body === "object" && body !== null ? (body as Partial<Problem>) : {};
  return new HarborError({ ...problem, status: response.status }, Number.isFinite(wait) && wait > 0 ? wait : null);
}
