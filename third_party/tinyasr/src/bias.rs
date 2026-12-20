//! Contextual (hotword) biasing hook for the RNN-T beam search.
//!
//! SONES PATCH (not upstream tinyasr): see `PATCHES.md` in this directory. Added by the sones project
//! (GPL-3.0-or-later, same license as tinyasr) for decoder-level biasing toward a clinical lexicon. The library only
//! defines the hook and calls it from `beam_rnnt`; the host (sones) owns the phrase graph, the weights and the guard.
//!
//! Semantics: every hypothesis carries a bias state (`u32`) and the sum of the bias deltas it received. The host
//! returns, for each piece of text a hypothesis grows by, the next state and a score delta (a bonus while a listed
//! phrase is being matched, a negative delta that cancels the partial bonus when the match fails, so a failed prefix
//! nets zero). Deltas are added to the candidate score *before* pruning; the acoustic log-probability of every
//! token is kept unchanged (`Token::logp`). Merged hypotheses have identical text and so identical bias state.

/// Host-side biasing graph and policy.
pub trait Bias: Send + Sync {
    /// The state of an empty hypothesis.
    fn start(&self) -> u32;
    /// The hypothesis' text grows by `text` (one output piece; the word-start marker `▁` is already a space):
    /// (next state, score delta).
    fn step(&self, state: u32, text: &str) -> (u32, f32);
    /// A token that failed the acoustic gate (see [`Bias::max_blank_prob`], [`Bias::min_token_logp`]) breaks any
    /// open match: (next state, delta), the delta cancelling the open partial bonus.
    fn abort(&self, state: u32) -> (u32, f32);
    /// End of the hypothesis: delta that settles an open match (a completed phrase keeps its bonus, a partial one is
    /// cancelled).
    fn finish(&self, state: u32) -> f32;
    /// Bias is only granted on a frame whose blank probability (for that hypothesis) is at most this: biasing never
    /// pushes a token into a frame the model reads as silence.
    fn max_blank_prob(&self) -> f32 {
        0.95
    }
    /// ... and only to a token whose own acoustic log-probability is at least this.
    fn min_token_logp(&self) -> f32 {
        -6.0
    }
    /// Consensus guard: may the biased transcript (`biased`) replace the unbiased one (`plain`) of the same audio?
    /// Called only when they differ. The host rejects a biased result that changes protected content (numbers,
    /// negations); the unbiased tokens are used then.
    fn accept(&self, plain: &str, biased: &str) -> bool {
        let _ = (plain, biased);
        true
    }
}
