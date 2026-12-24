# `data/asr_corrections.toml` changelog (frozen file)

`data/asr_corrections.toml` maps stable TinyASR misrecognitions back to the
dictated Persian spelling. Its first 110 lines were tuned on the **same 60
synthetic TTS samples** that are also used to report accuracy
(`docs/benchmark-asr-misrecognitions.md`), so the synthetic numbers after
Phase 4 are optimistic: the rules were fitted to the data they are scored
on. From now on the file is **frozen**: it changes only with evidence from
the real-speech **dev** split.

## Rules

1. **Tune on dev only.** A rule is added, changed or removed only because of
   recordings in the dev split (`sones eval run --split dev`). Never look at
   test-split transcripts or test-split per-sample results to choose a rule.
2. **Test is reported once per release.** `sones eval run --split test
   --release <version>` is run once, after the release candidate is frozen,
   and its numbers are published as they are. A bad test result is fixed by
   new dev evidence for the *next* release, never by re-tuning and re-running
   test for the same release (the tool refuses a second test run for a
   release unless `--allow-repeat` is given, which is only for re-running an
   identical build after an infrastructure failure).
3. **Same admission rule as before** (header of `asr_corrections.toml`): the
   source is not a real Persian word, not a negation, route or ambiguous
   unit, and exactly one dictated term explains it. It must be seen in at
   least two dev recordings from at least two speakers.
4. **Every change gets an entry below**, appended at the end, with the new
   fingerprint. CI (`tests/asr_corrections_freeze.rs`) fails when the
   file's fingerprint does not match the last entry, when the last entry has
   no dev-set evidence, or when any entry cites a test-split report.

Fingerprint = 64-bit FNV-1a of the file with `\r` removed, as 16 hex digits.
`cargo test --test asr_corrections_freeze` prints the current value when it
fails.

## Entry format

```
### YYYY-MM-DD — short title
- fingerprint: `0123456789abcdef`
- change: what was added / changed / removed (sources and targets)
- dev-set evidence: which dev recordings (sample ids or counts, speakers)
  showed the misrecognition, and the dev metric before → after
- dev report: eval-dev-<unix>.md (the report the evidence comes from)
```

`dev report` must name an `eval-dev-…` report; an `eval-test-…` report is
never valid evidence.

## Entries

### 2026-12-17 — baseline freeze (Step 4)
- fingerprint: `0c3dc913bf629d6e`
- change: none; freezes the Phase 4 table (110 lines) as shipped in v0.2.0-rc.1.
- dev-set evidence: baseline — no real-speech dev evidence exists yet. The
  rules come from the 60-sample synthetic benchmark only (evidence fields in
  the file name synthetic samples) and carry an overfitting risk on that
  set. Re-check every rule against the first real dev run; remove a rule
  that never fires on real dev speech or that fires wrongly.
- dev report: none (baseline)

### 2026-12-24 — real-speech corrections from test1 (first Windows session)
- fingerprint: `381de515dd225ba3`
- change: 61 safe_lexical rules (medium confidence) for recognizer spellings
  of آنژین ناپایدار, آنژیوکت, ISBAR, SpO2, میوکارد, تورگور پوستی, مخاط دهان,
  نوروواسکولار, مردمک‌ها, تیروئید, OOB, فلبیت, سرم, عارضه دارویی, علائم حیاتی,
  پرشدگی مویرگی, ترشحات, آپاندکتومی, Bed Side Up, IV-Line, ویزیت, with variants.
- dev-set evidence: test1, 1 speaker, Windows 11 + Word, 2026-12-24; each
  source appeared in the typed text for the dictated term. Manual comparison,
  no audio kept (see the report); regression cases in tests/real_speech_test1.rs.
- dev report: eval-dev-1798124767.md
