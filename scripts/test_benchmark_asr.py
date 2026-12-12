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


if __name__ == "__main__":
    unittest.main()
