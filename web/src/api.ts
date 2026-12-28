export interface Workflow { id: string; title: string; hint: string }
export interface AppState {
  key: "env" | "saved" | "none";
  model: string;
  models: { id: string; name: string }[];
  checker: string;
  pack: { id: string; title: string; workflows: Workflow[] };
}
export interface Project { id: number; name: string }
export interface DocInfo { id: number; name: string; first_page: number; page_count: number }
export interface Doc { id: number; name: string; first_page: number; pages: { number: number; text: string }[] }
export interface Evidence {
  document_id: number; document: string; page: number; quote: string; found: boolean; start: number; end: number;
}
export type Status = "verified" | "no_source" | "quote_not_found" | "not_supported" | "check_failed";
export interface Claim { section: string; text: string; evidence: Evidence[]; status: Status; reason: string }
export interface Answer { summary: string; summary_ok: boolean; summary_reason: string; claims: Claim[] }
export type RunEvent =
  | { type: "step"; kind: string; text: string }
  | { type: "context"; used: number; window: number }
  | { type: "usage"; total: number }
  | { type: "answer"; answer: Answer }
  | { type: "failed"; message: string }
  | { type: "stopped" };
export interface Run { id: number; question: string; workflow: string | null; status: string; events: RunEvent[] }
export interface ProjectDetail extends Project { documents: DocInfo[]; runs: Run[] }

export async function call<T = unknown>(method: string, path: string, body?: unknown): Promise<T> {
  let res: Response;
  try {
    res = await fetch(`/api${path}`, {
      method,
      headers: { "x-lawbot": "1", ...(body === undefined || body instanceof Blob ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : body instanceof Blob ? body : JSON.stringify(body),
    });
  } catch {
    throw new Error("Can't reach the app. Is it still running?");
  }
  const data = await res.json().catch(() => null);
  if (!res.ok) throw new Error(data?.error ?? (res.status === 413 ? "That file is too big. The limit is 60 MB." : `Something went wrong (${res.status}).`));
  return data as T;
}

/** Follows a run from its first event. Reconnecting replays, so `reset` runs on every connect. */
export function follow(id: number, reset: () => void, onEvent: (e: RunEvent) => void, onEnd: () => void): () => void {
  const source = new EventSource(`/api/runs/${id}/events`);
  source.onopen = reset;
  source.onmessage = (m) => onEvent(JSON.parse(m.data));
  source.addEventListener("end", () => { source.close(); onEnd(); });
  return () => source.close();
}
