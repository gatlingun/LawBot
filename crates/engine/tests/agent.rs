use async_trait::async_trait;
use engine::agent::*;
use engine::library::*;
use engine::model::*;
use engine::pack::Pack;
use engine::verify::Status;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;

struct Book;
const P4: &str = "A release must say plainly that it covers the shop\u{2019}s own negligence. This one does not.";
const P5: &str = "The mechanic admitted he returned the bicycle without testing the brake.";

impl Library for Book {
    fn documents(&self) -> anyhow::Result<Vec<DocInfo>> {
        Ok(vec![DocInfo {
            id: 1,
            name: "Opinion".into(),
            first_page: 4,
            page_count: 2,
        }])
    }
    fn pages(&self, _: i64, from: i64, to: i64) -> anyhow::Result<Vec<Page>> {
        Ok([(4, P4), (5, P5)]
            .into_iter()
            .filter(|(n, _)| (from..=to).contains(n))
            .map(|(number, t)| Page {
                number,
                text: t.into(),
            })
            .collect())
    }
    fn search(&self, _: &str) -> anyhow::Result<Vec<Hit>> {
        Ok(vec![])
    }
}

/// Plays back replies and keeps the requests.
struct Script {
    replies: Mutex<VecDeque<Result<Reply, ModelError>>>,
    seen: Mutex<Vec<Request>>,
}
impl Script {
    fn new(r: Vec<Result<Reply, ModelError>>) -> Self {
        Self {
            replies: Mutex::new(r.into()),
            seen: Mutex::new(vec![]),
        }
    }
}
#[async_trait]
impl Model for Script {
    fn name(&self) -> &str {
        "script"
    }
    fn context_window(&self) -> u64 {
        1000
    }
    async fn complete(&self, r: &Request) -> Result<Reply, ModelError> {
        self.seen.lock().unwrap().push(r.clone());
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("no more scripted replies")
    }
}

fn reply(blocks: Vec<Block>, stop: Stop) -> Result<Reply, ModelError> {
    Ok(Reply {
        blocks,
        stop,
        usage: Usage {
            input: 10,
            output: 1,
        },
    })
}
fn call(name: &str, input: Value) -> Result<Reply, ModelError> {
    reply(
        vec![Block::ToolUse {
            id: "t".into(),
            name: name.into(),
            input,
        }],
        Stop::ToolUse,
    )
}
fn verdict(ok: bool) -> Result<Reply, ModelError> {
    reply(
        vec![Block::Text(
            json!({"supported": ok, "reason": "r"}).to_string(),
        )],
        Stop::Done,
    )
}
fn claim(text: &str, page: i64, quote: &str) -> Value {
    json!({"section": "", "text": text, "evidence": [{"document_id": 1, "page": page, "quote": quote}]})
}
fn submit(claims: Value) -> Result<Reply, ModelError> {
    call("submit_answer", json!({"answer": "A", "claims": claims}))
}
fn pack() -> Pack {
    Pack {
        id: "x".into(),
        title: "X".into(),
        instructions: String::new(),
        workflows: vec![],
    }
}
async fn run(m: &Script, c: &Script) -> Result<Answer, RunError> {
    let pack = pack();
    Agent {
        model: m,
        checker: c,
        library: &Book,
        pack: &pack,
        limits: Limits {
            max_steps: 6,
            ..Default::default()
        },
        emit: &|_| {},
    }
    .run("q", None, &[])
    .await
}

#[tokio::test]
async fn verifies_with_both_checks_and_corrects_the_page() {
    // The quote is on page 4, but the model cites page 5.
    let m = Script::new(vec![
        call("read_pages", json!({"document_id": 1, "from": 1, "to": 99})),
        submit(json!([claim(
            "The release fails.",
            5,
            "covers the shop's own negligence"
        )])),
    ]);
    let c = Script::new(vec![verdict(true), verdict(true)]);
    let a = run(&m, &c).await.unwrap();
    assert_eq!(a.claims[0].status, Status::Verified);
    assert_eq!(a.claims[0].evidence[0].page, 4);
    assert!(a.summary_ok);
    // The checker sees the page and claim, and has no tools.
    let seen = c.seen.lock().unwrap();
    assert!(format!("{:?}", seen[0].messages).contains("This one does not"));
    assert!(seen[0].tools.is_empty());
}

#[tokio::test]
async fn invented_quote_never_reaches_the_checker_and_gets_one_retry() {
    let bad = || {
        submit(json!([claim(
            "Finch won.",
            4,
            "Finch prevails on all counts"
        )]))
    };
    let m = Script::new(vec![bad(), bad()]);
    let c = Script::new(vec![]);
    let a = run(&m, &c).await.unwrap();
    assert_eq!(a.claims[0].status, Status::QuoteNotFound);
    assert!(!a.summary_ok);
    assert!(format!("{:?}", m.seen.lock().unwrap()[1].messages).contains("failed the check"));
}

#[tokio::test]
async fn real_quote_that_does_not_support_the_claim_is_flagged() {
    let bad = || {
        submit(json!([claim(
            "The mechanic was fired.",
            5,
            "The mechanic admitted"
        )]))
    };
    let m = Script::new(vec![bad(), bad()]);
    let a = run(&m, &Script::new(vec![verdict(false), verdict(false)]))
        .await
        .unwrap();
    assert_eq!(a.claims[0].status, Status::NotSupported);
    assert!(a.claims[0].evidence[0].found);
}

#[tokio::test]
async fn failed_check_is_never_verified() {
    let m = Script::new(vec![submit(json!([claim(
        "x",
        5,
        "The mechanic admitted"
    )]))]);
    let a = run(&m, &Script::new(vec![Err(ModelError::Busy)]))
        .await
        .unwrap();
    assert_eq!(a.claims[0].status, Status::CheckFailed);
}

#[tokio::test]
async fn claim_without_evidence_is_flagged_without_a_retry() {
    let m = Script::new(vec![submit(
        json!([{"section": "", "text": "Most courts agree.", "evidence": []}]),
    )]);
    let a = run(&m, &Script::new(vec![])).await.unwrap();
    assert_eq!(a.claims[0].status, Status::NoSource);
}

#[tokio::test]
async fn plain_text_is_nudged_then_shown_as_unchecked() {
    let t = || reply(vec![Block::Text("Just trust me.".into())], Stop::Done);
    let a = run(&Script::new(vec![t(), t()]), &Script::new(vec![]))
        .await
        .unwrap();
    assert_eq!(a.summary, "Just trust me.");
    assert!(!a.summary_ok);
}

#[tokio::test]
async fn stops_at_the_step_limit() {
    let m = Script::new((0..6).map(|_| call("list_documents", json!({}))).collect());
    let e = run(&m, &Script::new(vec![])).await.unwrap_err();
    assert!(e.to_string().contains("step limit"));
    assert!(format!("{:?}", m.seen.lock().unwrap()[5].messages).contains("out of room"));
}

#[tokio::test]
async fn only_an_identical_claim_keeps_its_verdict_on_the_second_try() {
    let same = || claim("The release fails.", 4, "This one does not");
    let quote = "The mechanic admitted";
    let m = Script::new(vec![
        submit(json!([same(), claim("He skipped the test.", 5, quote)])),
        // The second claim now says something else on the same evidence.
        submit(json!([same(), claim("He was fired.", 5, quote)])),
    ]);
    // First try: one passes, one fails, and the summary fails. Second try: the
    // changed claim and the summary are asked about again, the same one isn't.
    let c = Script::new(vec![
        verdict(true),
        verdict(false),
        verdict(false),
        verdict(false),
        verdict(true),
    ]);
    let a = run(&m, &c).await.unwrap();
    assert_eq!(a.claims[0].status, Status::Verified);
    assert_eq!(a.claims[1].status, Status::NotSupported);
    let seen = c.seen.lock().unwrap();
    assert_eq!(seen.len(), 5);
    assert!(format!("{:?}", seen[3].messages).contains("He was fired."));
}

#[tokio::test]
async fn a_new_quote_or_a_failed_check_is_asked_about_again() {
    let m = Script::new(vec![
        submit(json!([
            claim("The release fails.", 4, "This one does not"),
            claim("He skipped the test.", 5, "The mechanic admitted"),
            claim("Fails.", 5, "invented words"),
        ])),
        submit(json!([
            claim("The release fails.", 4, "A release must say plainly"),
            claim("He skipped the test.", 5, "The mechanic admitted"),
        ])),
    ]);
    // The first verdict was a yes, but for a different quote. The second never
    // came. Neither may carry over, so both end up flagged.
    let c = Script::new(vec![
        verdict(true),
        Err(ModelError::Busy),
        verdict(true),
        verdict(false),
        verdict(false),
    ]);
    let a = run(&m, &c).await.unwrap();
    assert_eq!(a.claims[0].status, Status::NotSupported);
    assert_eq!(a.claims[1].status, Status::NotSupported);
}
