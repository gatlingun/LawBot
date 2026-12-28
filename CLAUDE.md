Read SPEC.md first. "Rules that must hold" are not up for trade-offs.

- Test: `cargo test`, `cargo clippy --all-targets`, `cd web && npm run build`.
- To run without a key, use the stand-in API described in README.md.
- Any change to `verify.rs` or `quote.rs` needs a test for the case that should fail, not only the one that should pass.
- Look up current Gemini API behavior in the docs (https://ai.google.dev/gemini-api/docs) before you change `gemini.rs` or the model list in `api.rs`. Only list models with a free tier.
