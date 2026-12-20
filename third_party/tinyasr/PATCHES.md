# Local patches to the vendored tinyasr

Upstream: <https://github.com/dkaraush/tinyasr> at `8ca4715e57fce38e7e48a3fc2558776dd29b1d53`
(GPL-3.0-or-later, see `LICENSE`). Sones is GPL-3.0 as well, so these
modifications are distributed under the same license, with the full
corresponding source in this repository.

Every changed line carries a `SONES PATCH` comment. `scripts/vendor_deps.py`
would overwrite them: re-apply this patch after any re-vendoring.

## 1. Contextual biasing hook (v0.3.0, 2026-12-20)

Owner-approved (2026-12-20) decoder-level biasing toward the clinical lexicon.
The library gains only a **hook**; the phrase graph, weights, gates and the
protected-content guard live in sones (`src/asr/bias.rs`).

| File | Change |
|---|---|
| `src/bias.rs` (new) | `Bias` trait: `start`, `step(state, text) -> (state, delta)`, `abort`, `finish`, gates (`max_blank_prob`, `min_token_logp`) and the guard `accept(plain, biased)`. |
| `src/model.rs` | `Hyp` gains the bias state `bs` and the bias score `bz` (kept apart from the acoustic `logp`; `Token::logp` stays acoustic). `Model.bias: Option<Arc<dyn Bias>>`. `beam_rnnt` adds the gated delta to each candidate before pruning and reports whether any delta reached a kept candidate. `search` (RNN-T, beam > 1, bias set): biased search; if any delta fired, also the plain search, and the biased tokens are used only when identical or when `Bias::accept` approves them. |
| `src/lib.rs` | `mod bias`, `pub use bias::Bias`, `Models::set_bias`, `Models::pieces`. |

Not biased: greedy decoding (beam 1, the streaming partials and `low_cpu`
mid-sentence refreshes) and TDT models (`beam_tdt`). With no bias set the
decoder is token-for-token the upstream one.

The design is our own implementation (text-level Aho-Corasick with cancel
semantics as in icefall/sherpa hotwords). No code was copied from the
Shenava-Rizeh `tinyasr-lm-fusion-hotwords.patch` (GPL-3.0-or-later too, so it
would have been license-compatible; it targets upstream `bcf0eb10`, scores
whole words only and adds KenLM fusion that sones does not use).
