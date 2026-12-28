// A stand-in for the Claude API, so the app can be tried and tested without a
// key. It only knows samples/harlow-v-finch.pdf, and its answers are scripted.
//
//   node dev/fake-claude.mjs
//   ANTHROPIC_BASE_URL=http://127.0.0.1:4199 ANTHROPIC_API_KEY=fake cargo run
import { createServer } from "node:http";

const delay = Number(process.env.DELAY ?? 400);
let id = 0;
const use = (name, input) => ({ type: "tool_use", id: `toolu_${++id}`, name, input });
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
  [{ type: "text", text: "Find the release and causation passages, then check each quote." }, use("list_documents", {})],
  [use("read_pages", { document_id: 1, from: 1, to: 3 }), use("search", { query: "release negligence" })],
  [use("submit_answer", { answer, claims: first })],
  [use("submit_answer", { answer, claims: second })],
];

createServer(async (req, res) => {
  let raw = "";
  for await (const c of req) raw += c;
  const send = (status, body) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(body)); };
  if (req.headers["x-api-key"] === "bad") return send(401, { error: { message: "invalid x-api-key" } });
  if (req.method === "GET") return send(200, { data: [] });
  const body = JSON.parse(raw);
  await new Promise((r) => setTimeout(r, delay));
  const usage = { input_tokens: Math.round(raw.length / 4), output_tokens: 120 };
  if (body.output_config) {
    const text = body.messages[0].content[0].text;
    const c = text.split("<claim>")[1];
    const no = c.includes("shop caused the injury") ? "The page says a jury could find this, not that the court did."
      : c.includes("fired") ? "The page never says what happened to the mechanic." : null;
    return send(200, { content: [{ type: "text", text: JSON.stringify({ reason: no ?? "The page says this directly.", supported: !no }) }], stop_reason: "end_turn", usage });
  }
  // The turn number within this run: assistant tool turns so far.
  const turn = body.messages.filter((m) => m.role === "assistant" && m.content.some((b) => b.type === "tool_use")).length;
  send(200, { content: script[Math.min(turn, script.length - 1)], stop_reason: "tool_use", usage });
}).listen(4199, "127.0.0.1", () => console.log("Fake Claude on http://127.0.0.1:4199"));
