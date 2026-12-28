import "@fontsource-variable/schibsted-grotesk/index.css";
import "@fontsource-variable/source-serif-4/index.css";
import "./style.css";
import { call, follow, type Answer, type AppState, type Claim, type Doc, type Project, type ProjectDetail, type Run } from "./api";
import { dialog, h } from "./dom";

const root = document.getElementById("app")!;
let state: AppState;
let projects: Project[] = [];
let project: ProjectDetail | null = null;
let doc: Doc | null = null;
let selected: { run: number; claim: number } | null = null;
let workflow: string | null = null;
let unfollow: (() => void) | null = null;
const openSteps = new Set<number>();
const FREE_TIER = "On the free tier, Google may use what the agent reads to improve its products, and people may review it. Don’t add confidential or personal documents.";

const docPane = h("section", { class: "doc-pane", "aria-label": "Document" });
const chat = h("div", { class: "chat" });
const meter = h("div", { class: "meter" });
const picks = h("div", { class: "picks", role: "group", "aria-label": "Workflows" });
const input = h("textarea", { id: "ask", rows: "1", placeholder: "Ask about these documents" });
const send = h("button", { class: "primary", type: "submit" }, "Send");
const header = h("header", {});
const agentPane = h("section", { class: "agent-pane", "aria-label": "Agent" }, chat, meter, picks,
  h("form", { class: "composer", onsubmit: (e: Event) => { e.preventDefault(); running() ? stop() : ask(); } },
    h("label", { class: "hidden", for: "ask" }, "Your question"), input, send));
const toast = h("div", { class: "toast", role: "alert", hidden: true });

function fail(e: unknown) {
  toast.textContent = e instanceof Error ? e.message : String(e);
  toast.hidden = false;
  clearTimeout(Number(toast.dataset.timer));
  toast.dataset.timer = String(setTimeout(() => (toast.hidden = true), 8000));
}
/** Runs an action and shows its error instead of losing it. */
const act = (f: () => unknown) => async () => { try { await f(); } catch (e) { fail(e); } };

const running = () => project?.runs.find((r) => r.status === "running");
const last = (r: Run) => r.events[r.events.length - 1];
const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
const short = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1).replace(".0", "")}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));

// ---------- header ----------

function drawHeader() {
  header.replaceChildren(
    h("select", {
      "aria-label": "Project",
      onchange: (e: Event) => {
        const v = (e.target as HTMLSelectElement).value;
        act(() => (v === "new" ? newProject() : openProject(Number(v))))();
      },
    },
      ...projects.map((p) => h("option", { value: p.id, selected: p.id === project?.id }, p.name)),
      h("option", { value: "new" }, "New project")),
    h("span", { class: "pack" }, `${state.pack.title} pack`),
    h("span", { class: "grow" }),
    h("span", { class: "where" }, "Pages it reads go to Google"),
    h("button", { type: "button", onclick: settings }, state.key === "none" ? "Add API key" : "Settings"),
  );
}

function settings() {
  const key = h("input", { id: "key", type: "password", autocomplete: "off", placeholder: state.key === "saved" ? "A key is saved" : "Paste your key" });
  const note = h("p", { class: "note", role: "status" });
  const save = async (e: Event) => {
    e.preventDefault();
    note.textContent = "Checking the key";
    try {
      await call("PUT", "/key", { key: key.value });
      await reload();
      d.close();
    } catch (err) { note.textContent = (err as Error).message; }
  };
  const d = dialog("Settings",
    h("form", { onsubmit: save },
      h("label", { for: "key" }, "Gemini API key"),
      state.key === "env"
        ? h("p", { class: "note" }, "Set by the GEMINI_API_KEY variable.")
        : h("div", { class: "row" }, key, h("button", { class: "primary", type: "submit" }, "Save")),
      note,
      h("p", { class: "note" }, "Get a free key from ", h("a", { href: "https://aistudio.google.com/apikey", target: "_blank", rel: "noreferrer" }, "Google AI Studio"), ". The key stays on this machine."),
      h("p", { class: "warn" }, FREE_TIER),
      state.key === "saved" && h("button", { class: "quiet", type: "button", onclick: act(async () => { await call("DELETE", "/key"); await reload(); d.close(); }) }, "Remove saved key")),
    h("label", { for: "model" }, "Model"),
    h("select", { id: "model", onchange: (e: Event) => act(async () => { await call("PUT", "/model", { model: (e.target as HTMLSelectElement).value }); await reload(); })() },
      ...state.models.map((m) => h("option", { value: m.id, selected: m.id === state.model }, m.name)),
      h("option", { disabled: true }, "Local model (coming later)")),
    h("p", { class: "note" }, "Claims are checked separately by Gemini 3.5 Flash-Lite."),
    project && h("button", {
      class: "danger", type: "button",
      onclick: act(async () => {
        if (!confirm(`Delete “${project!.name}” with its documents and answers? This can't be undone.`)) return;
        await call("DELETE", `/projects/${project!.id}`);
        d.close();
        project = null;
        await start();
      }),
    }, "Delete this project"));
}

async function reload() {
  state = await call<AppState>("GET", "/state");
  drawHeader();
}

// ---------- projects ----------

function newProject() {
  drawHeader();
  const name = h("input", { id: "name", maxlength: "200", required: true, placeholder: "Harlow v. Finch Cycles" });
  const d = dialog("New project", h("form", {
    onsubmit: (e: Event) => {
      e.preventDefault();
      act(async () => {
        const { id } = await call<{ id: number }>("POST", "/projects", { name: name.value });
        projects = await call<Project[]>("GET", "/projects");
        d.close();
        await openProject(id);
      })();
    },
  }, h("label", { for: "name" }, "Name"), h("div", { class: "row" }, name, h("button", { class: "primary", type: "submit" }, "Create"))));
}

async function openProject(id: number) {
  unfollow?.();
  project = await call<ProjectDetail>("GET", `/projects/${id}`);
  try { localStorage.setItem("project", String(id)); } catch { /* only a convenience */ }
  doc = null;
  selected = null;
  workflow = null;
  const first = project.documents[0];
  if (first) doc = await call<Doc>("GET", `/documents/${first.id}`);
  drawAll();
  const live = running();
  if (live) watch(live);
}

// ---------- document side ----------

async function openDoc(id: number) {
  if (doc?.id !== id) doc = await call<Doc>("GET", `/documents/${id}`);
  drawDoc();
}

async function upload(files: FileList | File[]) {
  if (!project) return;
  for (const f of files) {
    try {
      const r = await call<{ id: number; blank_pages: number }>("POST", `/projects/${project.id}/documents?name=${encodeURIComponent(f.name)}`, f);
      project.documents = (await call<ProjectDetail>("GET", `/projects/${project.id}`)).documents;
      await openDoc(r.id);
      if (r.blank_pages) fail(`${plural(r.blank_pages, "page")} in ${f.name} had no text, probably scans. The agent can't read those.`);
    } catch (e) { fail(new Error(`${f.name}: ${(e as Error).message}`)); }
  }
  drawChat();
}

function picker() {
  const file = h("input", { type: "file", multiple: true, accept: ".pdf,.txt,.md", class: "hidden", "aria-label": "Add files", tabindex: "-1", onchange: () => file.files && upload(file.files) });
  return file;
}

/** The passages to highlight: the selected claim strong, the rest of that answer soft. */
function marks(page: number): { start: number; end: number; strong: boolean }[] {
  if (!selected || !doc) return [];
  const run = project?.runs.find((r) => r.id === selected!.run);
  const e = run && last(run);
  if (e?.type !== "answer") return [];
  return e.answer.claims
    .flatMap((c, i) => c.evidence.filter((x) => x.found && x.document_id === doc!.id && x.page === page).map((x) => ({ start: x.start, end: x.end, strong: i === selected!.claim })))
    .sort((a, b) => a.start - b.start);
}

function pageText(text: string, page: number): Node[] {
  const ms = marks(page);
  const cuts = [...new Set([0, text.length, ...ms.flatMap((m) => [m.start, m.end])])].sort((a, b) => a - b);
  return cuts.slice(0, -1).map((a, i) => {
    const b = cuts[i + 1]!;
    const over = ms.filter((m) => m.start <= a && m.end >= b);
    const s = text.slice(a, b);
    return over.length ? h("mark", { class: over.some((m) => m.strong) ? "strong" : "" }, s) : document.createTextNode(s);
  });
}

function drawDoc(scroll = false) {
  const file = picker();
  const add = h("button", { class: "tab add", type: "button", onclick: () => file.click() }, "Add file");
  if (!project) return docPane.replaceChildren();
  if (!doc) {
    docPane.replaceChildren(file, h("div", { class: "empty" },
      h("h1", {}, "Add the documents to work from"),
      h("p", {}, "Drop PDF, TXT or MD files here. The agent only uses what’s in this project."),
      h("p", { class: "warn" }, FREE_TIER),
      h("button", { class: "primary", type: "button", onclick: () => file.click() }, "Choose files")));
    return;
  }
  const d = doc;
  const keep = docPane.querySelector(".pages")?.scrollTop ?? 0;
  const pages = h("div", { class: "pages", tabindex: "0", "aria-label": d.name },
    ...d.pages.map((p) => h("article", { id: `page-${p.number}` },
      h("div", { class: "page-head" }, h("span", {}, d.name), h("span", {}, `pg ${p.number}`)),
      p.text.trim() ? h("p", {}, ...pageText(p.text, p.number)) : h("p", { class: "note" }, "No text on this page."))));
  docPane.replaceChildren(file,
    h("nav", { "aria-label": "Documents" },
      ...project.documents.map((x) => h("button", { class: "tab", type: "button", "aria-current": x.id === d.id ? "true" : undefined, onclick: act(() => openDoc(x.id)) }, x.name)), add),
    h("div", { class: "doc-tools" },
      h("label", { for: "first" }, "First page is pg"),
      h("input", {
        id: "first", type: "number", min: "0", max: "100000", value: d.first_page,
        onchange: (e: Event) => act(async () => {
          await call("PATCH", `/documents/${d.id}`, { first_page: Number((e.target as HTMLInputElement).value) });
          selected = null;
          doc = null;
          await openProject(project!.id);
          await openDoc(d.id);
        })(),
        disabled: project.runs.length > 0,
        title: project.runs.length ? "Set before the first question, so page numbers in answers stay right" : "Match the printed page number",
      }),
      h("span", { class: "grow" }),
      h("button", {
        class: "quiet", type: "button", disabled: !!running(),
        onclick: act(async () => {
          if (!confirm(`Remove “${d.name}”? Answers that cite it will lose their source.`)) return;
          await call("DELETE", `/documents/${d.id}`);
          await openProject(project!.id);
        }),
      }, "Remove")),
    pages);
  const mark = scroll && pages.querySelector("mark.strong");
  if (mark) mark.scrollIntoView({ block: "center" });
  else pages.scrollTop = keep;
}

// ---------- agent side ----------

const LABEL: Record<Claim["status"], string> = {
  verified: "Verified",
  no_source: "Unverified: no source",
  quote_not_found: "Unverified: quote not found",
  not_supported: "Unverified: the page doesn’t support this",
  check_failed: "Unverified: the check didn’t finish",
};

async function pick(run: Run, i: number, c: Claim) {
  selected = selected?.run === run.id && selected.claim === i ? null : { run: run.id, claim: i };
  const e = c.evidence.find((x) => x.found);
  if (selected && e && project?.documents.some((d) => d.id === e.document_id)) {
    if (doc?.id !== e.document_id) doc = await call<Doc>("GET", `/documents/${e.document_id}`);
    show("doc-first");
    drawDoc(true);
  } else drawDoc();
  drawChat();
}

function claimCard(run: Run, c: Claim, i: number) {
  const on = selected?.run === run.id && selected.claim === i;
  const ok = c.status === "verified";
  const pages = [...new Set(c.evidence.filter((e) => e.found).map((e) => `pg ${e.page}`))].join(", ");
  return h("div", { class: `claim${ok ? "" : " flagged"}${on ? " on" : ""}` },
    h("button", { type: "button", "aria-expanded": String(on), onclick: act(() => pick(run, i, c)) },
      h("span", {}, c.text),
      h("span", { class: "status" }, ok ? `${LABEL.verified}, ${pages}` : LABEL[c.status])),
    on && h("div", { class: "why" },
      ...c.evidence.map((e) => h("p", {}, h("strong", {}, e.found ? `Quote found, pg ${e.page}: ` : "Quote not found: "), `“${e.quote}”`)),
      c.reason && h("p", {}, h("strong", {}, c.evidence.length && c.status !== "quote_not_found" ? "Checker: " : ""), c.reason)));
}

function answerView(run: Run, a: Answer) {
  const nodes: Node[] = [h("p", { class: "summary" }, a.summary)];
  if (!a.summary_ok) nodes.push(h("p", { class: "warn" }, h("strong", {}, "Unverified summary. "), a.summary_reason));
  let section = "";
  const flagged = a.claims.filter((c) => c.status !== "verified").length;
  if (a.claims.length) nodes.push(h("p", { class: "tally" }, `${a.claims.length - flagged} of ${a.claims.length} verified`));
  a.claims.forEach((c, i) => {
    if (c.section !== section) {
      section = c.section;
      if (section) nodes.push(h("h2", {}, section));
    }
    nodes.push(claimCard(run, c, i));
  });
  nodes.push(h("a", { href: `/api/runs/${run.id}/export`, download: "" }, "Export as Markdown"));
  return nodes;
}

function runView(run: Run) {
  const steps = run.events.filter((e) => e.type === "step");
  const e = last(run);
  const live = run.status === "running";
  const flow = state.pack.workflows.find((w) => w.id === run.workflow);
  const open = live || openSteps.has(run.id);
  return h("article", { class: "run" },
    h("div", { class: "question" }, flow && flow.title !== run.question ? h("strong", {}, `${flow.title}. `) : null, run.question),
    steps.length > 0 && !live && h("button", {
      class: "steps-toggle", type: "button", "aria-expanded": String(open),
      onclick: () => { open ? openSteps.delete(run.id) : openSteps.add(run.id); drawChat(); },
    }, open ? "Hide steps" : `Show ${plural(steps.length, "step")}`),
    open && steps.length > 0 && h("ol", { class: "steps" }, ...steps.map((s) => h("li", {}, h("span", { class: "kind" }, s.kind), h("span", {}, s.text)))),
    live && h("p", { class: "working" }, "Working"),
    ...(e?.type === "answer" ? answerView(run, e.answer) : []),
    e?.type === "failed" && h("p", { class: "warn" }, e.message),
    e?.type === "stopped" && h("p", { class: "note" }, "You stopped this run."));
}

function drawChat() {
  const runs = project?.runs ?? [];
  chat.replaceChildren(...(runs.length ? runs.map(runView) : [
    h("div", { class: "empty" }, h("h1", {}, "Ask, then check the source"),
      h("p", {}, "Each claim in an answer links to its passage. Anything that can’t be verified is flagged.")),
  ]));
  let used = 0, window = 0, total = 0;
  for (const e of runs[runs.length - 1]?.events ?? []) {
    if (e.type === "context") ({ used, window } = e);
    if (e.type === "usage") total = e.total;
  }
  meter.replaceChildren(...(window ? [
    h("span", {}, `Context ${short(used)} of ${short(window)}`),
    h("progress", { max: window, value: used, "aria-label": "Context used" }),
    h("span", {}, `${short(total)} tokens this run`),
  ] : []));
  picks.replaceChildren(...state.pack.workflows.map((w) => h("button", {
    type: "button", "aria-pressed": String(workflow === w.id),
    onclick: () => { workflow = workflow === w.id ? null : w.id; drawChat(); input.focus(); },
  }, w.title)));
  input.placeholder = state.pack.workflows.find((w) => w.id === workflow)?.hint ?? "Ask about these documents";
  send.textContent = running() ? "Stop" : "Send";
  send.disabled = !project;
}

const ask = act(async () => {
  if (!project || (!input.value.trim() && !workflow)) return;
  if (state.key === "none") return settings();
  if (!project.documents.length) throw new Error("Add a document first.");
  const question = input.value.trim();
  const { id } = await call<{ id: number }>("POST", `/projects/${project.id}/runs`, { question, workflow });
  const run: Run = { id, question: question || state.pack.workflows.find((w) => w.id === workflow)!.title, workflow, status: "running", events: [] };
  project.runs.push(run);
  input.value = "";
  grow();
  workflow = null;
  selected = null;
  watch(run);
  drawDoc();
});

const stop = act(async () => { const r = running(); if (r) await call("POST", `/runs/${r.id}/stop`); });

function watch(run: Run) {
  unfollow?.();
  const draw = () => {
    const near = chat.scrollHeight - chat.scrollTop - chat.clientHeight < 160;
    drawChat();
    if (near) chat.scrollTop = chat.scrollHeight;
  };
  unfollow = follow(run.id, () => { run.events = []; }, (e) => { run.events.push(e); draw(); }, () => {
    const e = last(run);
    run.status = e?.type === "answer" ? "done" : e?.type === "stopped" ? "stopped" : "failed";
    drawDoc();
    drawChat();
    // Start reading at the question, not at the end of a long answer.
    chat.lastElementChild?.scrollIntoView({ block: "start" });
  });
  drawChat();
  chat.scrollTop = chat.scrollHeight;
}

// ---------- layout ----------

/** On narrow screens only one side shows at a time. */
function show(side: "doc-first" | "agent-first") {
  root.className = side;
  sides.querySelectorAll("button").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.side === side)));
}
const sides = h("div", { class: "sides", role: "group", "aria-label": "View" },
  h("button", { type: "button", "data-side": "doc-first", onclick: () => show("doc-first") }, "Document"),
  h("button", { type: "button", "data-side": "agent-first", onclick: () => show("agent-first") }, "Agent"));

function drawAll() { drawHeader(); drawDoc(); drawChat(); }

function grow() { input.style.height = "auto"; input.style.height = `${Math.min(input.scrollHeight, 180)}px`; }
input.addEventListener("input", grow);
input.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); if (!running()) ask(); }
});
docPane.addEventListener("dragover", (e) => { e.preventDefault(); docPane.classList.add("drop"); });
docPane.addEventListener("dragleave", () => docPane.classList.remove("drop"));
docPane.addEventListener("drop", (e) => { e.preventDefault(); docPane.classList.remove("drop"); if (e.dataTransfer?.files.length) upload(e.dataTransfer.files); });

async function start() {
  state = await call<AppState>("GET", "/state");
  projects = await call<Project[]>("GET", "/projects");
  if (!projects.length) {
    await call("POST", "/projects", { name: "My first project" });
    projects = await call<Project[]>("GET", "/projects");
  }
  let saved = 0;
  try { saved = Number(localStorage.getItem("project")); } catch { /* only a convenience */ }
  await openProject((projects.find((p) => p.id === saved) ?? projects[0]!).id);
}

root.append(header, sides, h("main", {}, docPane, agentPane), toast);
show("agent-first");
start().catch(fail);
