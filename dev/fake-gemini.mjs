// A stand-in for the Gemini API, so the app can be tried and tested without a
// key. It only knows samples/harlow-v-finch.pdf, and its answers are scripted.
// LIMIT=n answers every nth request with a per-minute limit, as the free tier does.
//
//   node dev/fake-gemini.mjs
//   GEMINI_BASE_URL=http://127.0.0.1:4199 GEMINI_API_KEY=fake cargo run
import { createServer } from "node:http";

const delay = Number(process.env.DELAY ?? 400);
const limit = Number(process.env.LIMIT ?? 0);
let id = 0, asked = 0;
const use = (name, input) => ({ name, input });
const claim = (section, text, page, quote) => ({ section, text, evidence: quote ? [{ document_id: 1, page, quote }] : [] });

const good = [
  claim("Release", "The release fails because it never mentions the shop's own negligence.", 2, "A release must say plainly that it covers the shop's own negligence."),
  claim("Causation", "The mechanic admitted he did not test the brake.", 3, "The mechanic admitted he returned the bicycle without testing the brake."),
];
const first = [...good,
  claim("Causation", "The court found that the shop caused the injury.", 3, "A jury could find that skipping the test caused the failure."),
  claim("Release", "Most courts require a release to use the word negligence.", 0, null)];
const second = [...good,
  claim("Causation", "Causation goes to a jury. The court did not decide it.", 3, "A jury could find that skipping the test caused the failure."),
  claim("Causation", "The mechanic was fired after the crash.", 3, "The mechanic admitted he returned the bicycle without testing the brake."),
  claim("Release", "Most courts require a release to use the word negligence.", 0, null)];
const answer = "No, the release does not block the claim. Causation goes to a jury.";

const script = [
  ["Find the release and causation passages, then check each quote.", use("list_documents", {})],
  [use("read_pages", { document_id: 1, from: 1, to: 3 }), use("search", { query: "release negligence" })],
  [use("submit_answer", { answer, claims: first })],
  [use("submit_answer", { answer, claims: second })],
];

createServer(async (req, res) => {
  let raw = "";
  for await (const c of req) raw += c;
  const send = (status, body) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };
  const error = (code, message, details) => send(code, [{ error: { code, message, details } }]);
  if (req.headers.authorization === "Bearer bad") return error(400, "Please pass a valid API key");
  if (req.method === "GET") return send(200, { data: [] });
  if (limit && ++asked % limit === 0) return error(429, "Quota exceeded", [{ violations: [{ quotaId: "RequestsPerMinutePerProject-FreeTier" }] }, { retryDelay: "5s" }]);
  const body = JSON.parse(raw);
  await new Promise((r) => setTimeout(r, delay));
  const prompt = Math.round(raw.length / 4);
  const reply = (message, finish_reason) => send(200, {
    choices: [{ message: { role: "assistant", ...message }, finish_reason }],
    usage: { prompt_tokens: prompt, completion_tokens: 120, total_tokens: prompt + 120 },
  });
  if (body.response_format) {
    const c = body.messages.at(-1).content.split("<claim>")[1];
    const no = c.includes("shop caused the injury") ? "The page says a jury could find this, not that the court did."
      : c.includes("fired") ? "The page never says what happened to the mechanic." : null;
    return reply({ content: JSON.stringify({ reason: no ?? "The page says this directly.", supported: !no }) }, "stop");
  }
  // Like the real API, refuse a tool turn that lost its thought signature.
  const turns = body.messages.filter((m) => m.role === "assistant" && m.tool_calls);
  if (turns.some((m) => !m.tool_calls[0].extra_content?.google?.thought_signature)) return error(400, "Function call is missing a thought_signature");
  // The turn number within this run is the number of tool turns so far.
  const parts = script[Math.min(turns.length, script.length - 1)];
  const calls = parts.filter((p) => p.name).map((p, i) => ({
    id: `call_${++id}`, type: "function", function: { name: p.name, arguments: JSON.stringify(p.input) },
    ...(i === 0 ? { extra_content: { google: { thought_signature: `sig${id}` } } } : {}),
  }));
  reply({ content: parts.find((p) => typeof p === "string") ?? null, tool_calls: calls }, "tool_calls");
}).listen(4199, process.env.BIND ?? "127.0.0.1", () => console.log("Fake Gemini on http://127.0.0.1:4199"));
