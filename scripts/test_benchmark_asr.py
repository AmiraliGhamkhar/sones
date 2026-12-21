import importlib.util
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("benchmark_asr.py")
spec = importlib.util.spec_from_file_location("benchmark_asr", SCRIPT)
benchmark = importlib.util.module_from_spec(spec)
assert spec.loader is not None
spec.loader.exec_module(benchmark)


class MetricsTests(unittest.TestCase):
    def test_perfect_word_and_character_scores(self):
        self.assertEqual(
            benchmark.error_counts("Dose 5 mg", "Dose 5 mg"),
            {"word_errors": 0, "reference_words": 3, "character_errors": 0,
             "reference_characters": 9, "word_errors_normalized": 0,
             "reference_words_normalized": 3, "character_errors_normalized": 0,
             "reference_characters_normalized": 9},
        )

    def test_unicode_nfkc_and_casefold_are_applied(self):
        counts = benchmark.error_counts("ＡBC", "abc")
        self.assertEqual(counts["word_errors"], 0)
        self.assertEqual(counts["character_errors"], 0)

    def test_numeric_and_negation_phrases_are_independent(self):
        sample = {
            "numbers_units": ["120/80 mmHg"],
            "medication_dosages": ["5 mg IV"],
            "negations": ["no infection"],
        }
        scores = benchmark.score_annotations("BP 120/80 mmHg, 5 mg IV; no infection", sample)
        self.assertEqual(scores["numbers_units"], {"correct": 1, "total": 1})
        self.assertEqual(scores["medication_dosages"], {"correct": 1, "total": 1})
        self.assertEqual(scores["negations"], {"correct": 1, "total": 1})
        changed = benchmark.score_annotations("BP 120/80 mmHg, 5 mg IV; infection", sample)
        self.assertEqual(changed["negations"], {"correct": 0, "total": 1})

    def test_cli_model_load_metric_is_parsed(self):
        self.assertEqual(benchmark.LOAD_RE.search("models: 42 ms load").group(1), "42")

    def test_cli_metric_line_is_parsed_with_unavailable_partial(self):
        line = (
            "decode: 123 ms (RTF 0.50); first_partial: n/a; "
            "finalization: 7 ms; events: 3"
        )
        match = benchmark.METRICS_RE.search(line)
        self.assertIsNotNone(match)
        self.assertEqual(match.groups(), ("123", "0.50", "n/a", "7", "3"))

    def test_missing_clinical_annotations_are_not_scored_as_perfect(self):
        scores = benchmark.score_annotations("text", {})
        self.assertEqual(scores["medical_terms"], {"correct": 0, "total": 0})

    def test_persian_normalization_ignores_orthography_not_meaning(self):
        n = benchmark.normalize_fa
        self.assertEqual(n("میلی\u200cگرم"), n("میلیگرم"))
        self.assertEqual(n("كي"), n("کی"))
        self.assertEqual(n("۱۲۰ روی ۸۰."), "120 روی 80")
        self.assertEqual(n("دما ۳۸٫۵ است"), "دما 38.5 است")
        self.assertEqual(n("BP 120/80, ok"), "bp 120/80 ok")
        self.assertNotEqual(n("120"), n("12"))
        counts = benchmark.error_counts("بیمار تب ندارد", "بیمار تب ندارد.")
        self.assertEqual(counts["word_errors"], 1)
        self.assertEqual(counts["word_errors_normalized"], 0)
        counts = benchmark.error_counts("بیمار تب ندارد", "بیمار تب دارد")
        self.assertEqual(counts["word_errors_normalized"], 1)

    def test_phrase_hits_are_whole_tokens(self):
        sample = {"numbers_units": ["80"]}
        self.assertEqual(benchmark.score_annotations("قند 180", sample)["numbers_units"],
                         {"correct": 0, "total": 1})
        self.assertEqual(benchmark.score_annotations("فشار 120 روی 80.", sample)["numbers_units"],
                         {"correct": 1, "total": 1})

    def test_term_format_is_case_sensitive(self):
        status = benchmark.term_format_status
        self.assertEqual(status("بیمار SpO2 94 درصد.", "SpO2"), "exact")
        self.assertEqual(status("بیمار Spo2 94 درصد.", "SpO2"), "miswritten")
        self.assertEqual(status("بیمار اکسیژن 94 درصد.", "SpO2"), "missing")
        self.assertEqual(status("Aspirin 80 میلی‌گرم", "aspirin"), "miswritten")
        self.assertEqual(status("ادم lower limb وجود ندارد", "lower limb"), "exact")
        self.assertEqual(status("ادم Lower limb وجود ندارد", "lower limb"), "miswritten")
        # Whole tokens only: "BID" does not hit inside "BIDS".
        self.assertEqual(status("BIDS", "BID"), "missing")
        # Edge punctuation and a ZWNJ-joined Persian suffix do not hide a term.
        self.assertEqual(status("در (ECG) تغییری نبود", "ECG"), "exact")
        self.assertEqual(status("در ECG\u200cها تغییری نبود", "ECG"), "exact")

    def test_term_format_counts_and_aggregate(self):
        sample = {"term_format": ["ECG", "ischemic", "MI"]}
        counts = benchmark.score_term_format("در ECG تغییرات Ischemic دیده نشد", sample)
        self.assertEqual(counts, {"exact": 1, "miswritten": 1, "missing": 1, "total": 3})
        self.assertEqual(benchmark.score_term_format("x", {}),
                         {"exact": 0, "miswritten": 0, "missing": 0, "total": 0})

    def test_style_violations(self):
        lint = {"capitalized_words": ["Foley", "Hb"], "capitalized_phrases": ["Morse Fall Scale"],
                "banned_tokens": ["BD", "QD", "U"]}
        v = benchmark.style_violations
        self.assertEqual(v("درد chest و aspirin BID", lint), [])
        self.assertEqual(v("درد Chest و Aspirin BD", lint), ["Chest", "Aspirin", "BD"])
        self.assertEqual(v("سوند Foley و Morse Fall Scale", lint), [])
        # An English-only sentence may start with a capital.
        self.assertEqual(v("Aspirin was stopped.", lint), [])
        self.assertEqual(v("Patient takes Aspirin daily.", lint), ["Aspirin"])

    def test_disfluency_counts(self):
        d = benchmark.disfluency_counts
        self.assertEqual(d("اِ بیمار بیمار تب ندارد"), {"fillers": 1, "repeats": 1})
        self.assertEqual(d("um the the patient, uh, is stable"), {"fillers": 2, "repeats": 1})
        # Numbers, negations, reduplication and letter names are not repeats.
        self.assertEqual(d("دوز 5 5 میلی‌گرم، نه نه، کم کم بهتر، سی سی یو"),
                         {"fillers": 0, "repeats": 0})
        # Punctuation between the words breaks the repeat.
        self.assertEqual(d("فشار، فشار خون"), {"fillers": 0, "repeats": 0})


class EndToEndTests(unittest.TestCase):
    """v0.3.1 nursing-report metrics."""

    def test_numbers_keep_their_units_and_skip_identifiers(self):
        self.assertEqual(benchmark.number_items("هپارین ۵۰۰۰ واحد و SpO2 96 درصد و q12h"),
                         [("5000", "units"), ("96", "%")])
        self.assertEqual(benchmark.number_items("1000 سی سی"), benchmark.number_items("1000 mL"))
        self.assertNotEqual(benchmark.number_items("20 میلی گرم"), benchmark.number_items("20 میلی اکی والان"))

    def test_scores_and_pipeline_fidelity(self):
        sample = {"reference": "بی پی ۱۲۰ روی ۸۰ فلبیت ندارد", "typed_reference": "BP 120 روی 80 فلبیت ندارد",
                  "terms": ["BP", "فلبیت"], "numbers": ["120", "80"], "negations": ["ندارد"]}
        good = benchmark.end_to_end_scores(sample, "بی پی ۱۲۰ روی ۸۰ فلبیت ندارد", "BP 120 روی 80 فلبیت ندارد")
        self.assertEqual(good["e2e_word_errors"], 0)
        self.assertEqual((good["terms_hit"], good["numbers_hit"]), (2, 2))
        self.assertTrue(good["pipeline_numbers_unchanged"] and good["pipeline_negations_unchanged"])
        bad = benchmark.end_to_end_scores(sample, "بی پی ۱۲۰ روی ۸۰ فلبیت ندارد", "BP 12 روی 80 فلبیت دارد")
        self.assertFalse(bad["pipeline_numbers_unchanged"])
        self.assertFalse(bad["pipeline_negations_unchanged"])


if __name__ == "__main__":
    unittest.main()
