# LawBot

Ask questions about legal documents and check every answer against its source. The document sits on the left and the agent on the right. Anything the app can't verify is flagged.

## Run it

You need Docker and a free [Gemini API key](https://aistudio.google.com/apikey). Creating one takes a Google account and no payment details.

```sh
docker compose up --build
```

Open http://localhost:4180, choose **Add API key**, then add a PDF, TXT or MD file. The first build takes several minutes. `samples/harlow-v-finch.pdf` is a made-up case to try.

### The free tier

- **Don't add confidential or personal documents.** On the free tier, Google uses what you send, and the replies, to improve its products, and people may review it. [Google's terms](https://ai.google.dev/gemini-api/terms) say not to submit sensitive, confidential or personal information. Client files don't belong here.
- Google limits requests per minute and per day, and shows your numbers in [AI Studio](https://aistudio.google.com/rate-limit). LawBot waits out the per-minute limit and tells you when the daily one is used up. Daily limits reset at midnight Pacific time.
- Each model has its own quota, so when one runs out you can pick another in Settings. Every model listed there has a free tier.
- One question takes several requests: a few to read, then one for each claim and one for the summary.
- If billing is turned on for the key's Google Cloud project, usage is charged. Use a project without billing to stay free.
- The terms differ in the EEA, Switzerland and the UK. Read them before you offer this app to people there.

## What "verified" means

1. Code looks for the quoted words in the document. A quote that isn't there, or is too short to show anything, is flagged.
2. A separate, smaller Gemini model reads the page, and those around it, beside the claim and decides whether the page supports it. It doesn't see how the agent got there.

A claim is verified only if both pass. Failed claims go back to the agent once to fix. The summary is checked against the verified claims.

The second step is a model's judgment and can be wrong. Read the passage before you rely on it. This isn't legal advice.

## Privacy

Documents, answers and the key are stored in a Docker volume on your machine. Pages the agent reads are sent to Google, on the terms described above. The app has no login and only accepts connections from your own computer.

To delete everything: `docker compose down --volumes`.

## Logs

```sh
docker compose logs -f
```

The log shows each run's model calls, tool calls, checks, tokens and timings, plus imports, changes and failed requests. Lines from a run start with its id and project. It never holds questions, document text, file names or the API key.

For more detail, including page loads and each step:

```sh
RUST_LOG=info,engine=debug,lawbot=debug,pdf_extract=error,lopdf=error docker compose up
```

## Develop

You need Rust 1.88 or later and Node 22 or later.

```sh
cd web && npm install && npm run build && cd ..
cargo run
cargo test
```

To work without a key, run the stand-in API. It has scripted answers for the sample case only.

```sh
node dev/fake-gemini.mjs
GEMINI_BASE_URL=http://127.0.0.1:4199 GEMINI_API_KEY=fake DATA_DIR=/tmp/lawbot cargo run
```

See [SPEC.md](SPEC.md) for the design and what comes next.
