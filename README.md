# LawBot

Ask questions about legal documents and check every answer against its source. The document sits on the left and the agent on the right. Anything the app can't verify is flagged.

## Run it

You need Docker and a [Claude API key](https://platform.claude.com).

```sh
docker compose up --build
```

Open http://localhost:4180, choose **Add API key**, then add a PDF, TXT or MD file. The first build takes several minutes. `samples/harlow-v-finch.pdf` is a made-up case to try.

A Claude subscription can't be used to sign in to this app. It needs an API key, which is billed through the Claude Console.

## What "verified" means

1. Code looks for the quoted words in the document. A quote that isn't there is flagged.
2. A separate, smaller Claude model reads the page beside the claim and decides whether the page supports it. It doesn't see how the agent got there.

A claim is verified only if both pass. Failed claims go back to the agent once to fix. The summary is checked against the verified claims.

The second step is a model's judgment and can be wrong. Read the passage before you rely on it. This isn't legal advice.

## Privacy

Documents, answers and the key are stored in a Docker volume on your machine. Pages the agent reads are sent to the Claude API. The app has no login and only accepts connections from your own computer.

To delete everything: `docker compose down --volumes`.

## Develop

You need Rust 1.88 or later and Node 22 or later.

```sh
cd web && npm install && npm run build && cd ..
cargo run
cargo test
```

To work without a key, run the stand-in API. It has scripted answers for the sample case only.

```sh
node dev/fake-claude.mjs
ANTHROPIC_BASE_URL=http://127.0.0.1:4199 ANTHROPIC_API_KEY=fake DATA_DIR=/tmp/lawbot cargo run
```

See [SPEC.md](SPEC.md) for the design and what comes next.
