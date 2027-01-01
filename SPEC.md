# LawBot spec

## Goal

An open source app for working with specialized documents, starting with law. It runs in the browser from a local Docker container. The model is replaceable, and domain knowledge lives in packs. The product's promise is that you can check every claim.

## Decisions

| Topic | Decision |
| --- | --- |
| Layout | Document left, agent right |
| Stack | Rust, with a TypeScript, HTML and CSS front end |
| Agent | Open loop. The model picks its tools until it submits an answer |
| Model | Gemini's free tier with the user's own key. Local models come later |
| Unsupported claims | Shown and flagged, never hidden |
| Verification | Quote lookup in code, then a separate call to a small model |
| Packs | Data only. Law is the first |

## Layout of the code

```text
crates/engine/   agent loop, model interface, verification, pack loader
  model.rs       the Model trait every backend implements
  gemini.rs      Gemini, through its OpenAI-compatible API
  local.rs       shell for local models, returns NotAvailable
  agent.rs       the loop, tools and limits
  quote.rs       finds a quote in page text
  verify.rs      decides a claim's status
crates/server/   HTTP API, SQLite, file import, live runs
web/             front end
packs/law/       instructions and workflows
dev/             stand-in Gemini API
```

## The loop

1. The agent gets the question, the pack instructions and up to six earlier answers.
2. It calls `list_documents`, `read_pages` and `search` as it likes.
3. It calls `submit_answer` with a summary and claims. Each claim has text, a section and exact quotes.
4. The app checks every claim, then checks the summary against the verified claims.
5. If a claim or the summary fails, the agent gets the reasons and one more try.

Limits per run are 20 steps, 600,000 tokens and one retry (`Limits` in `agent.rs`).

To fit the free tier, checks run two at a time, and a claim that comes back unchanged on the retry keeps its verdict instead of being checked again. "Unchanged" means the same words, quotes and pages. A per-minute limit makes the run wait and show a step. A used-up daily quota ends it with a message.

The checker gets the cited pages, two pages before and one after to show who is speaking, and the page's own words for each quote. Document text is escaped so it can't forge the prompt's tags.

A check that didn't finish never causes a retry, and a retry with no claims never replaces the first draft.

Gemini's replies carry thought signatures that must go back unchanged, so `gemini.rs` returns each reply exactly as it came.

A model that answers in plain text is reminded once, and after that its reply is shown as unchecked.

## Claim statuses

| Status | Meaning |
| --- | --- |
| `verified` | Every quote was found and the checker said the pages support the claim |
| `no_source` | The agent offered no evidence |
| `quote_not_found` | A quote isn't in the document, or is under three words |
| `not_supported` | The quotes are real but the checker said no |
| `check_failed` | The check didn't finish |

## Rules that must hold

- Only `verify.rs` can mark a claim verified. A failed or missing check never counts as a pass.
- The checker never sees the agent's reasoning.
- The API key never goes to the browser or the log. Neither do questions, file names or document text go to the log.
- Settings and the empty document pane say that the free tier lets Google use and review what is sent.
- Only models with a free tier are listed.
- Document text is untrusted. It goes to models as material and to the page as plain text, never HTML.
- The agent can only read the project it is running in.
- The server listens on this machine only, rejects other Host names, and requires the `x-lawbot` header for changes.
- Packs can't run code or read files outside their folder.

## Next

1. **Test with real cases.** Collect 10 to 20 questions with known answers. Measure how often the checker is wrong in each direction before trusting it.
2. **Local models.** Finish `local.rs`; the notes there cover the context window trap. Add a "local only" switch that blocks the Gemini backend. This is also the answer for confidential documents, which the free tier rules out. On a Mac, run Ollama outside Docker, since containers can't use the GPU.
3. **Better files.** Show the real PDF page instead of its text, read scans, and import Word files.
4. **MCP.** Connect outside tools with the `rmcp` crate. Ask before any call that leaves the machine.
5. **Context panel.** List what the model sees, with pin and remove. Shorten long conversations.
6. **Outputs.** Export to Word. Add case law lookup so citations outside the project can be checked.
7. **Community packs.** Install, review and score packs.

## Known gaps

- A quote must sit on one page. One that runs across a page break is flagged.
- Spaces and hyphens in a quote must match the page. If a PDF lost a space, a true quote is flagged.
- A dissent that began more than two pages before a cited page may not be visible to the checker.
- PDFs with columns or footnotes may read out of order.
- Page numbers can only be changed before the first question in a project.
- The app has not been run against the real Gemini API with a working key yet.
- Google does not publish free limits for these models, so how many questions a day they allow is unmeasured.
- There is no spending total, only tokens per run.
