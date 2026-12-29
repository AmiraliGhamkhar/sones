#!/usr/bin/env python3
"""Build data/medical_lexicon.toml from the owner's dictionary + nursing templates.

Inputs (committed):
  data/lexicon/persian_english_medical_dictionary.csv
                                        owner dictionary (2026-12-21), 575 rows / 280 English
                                        concepts (شماره,فارسی,English,دسته,نوع,اختصارها و معادل‌های
                                        دیگر); the concept list and every concept's preferred
                                        Persian term («اصلی») come from here
  data/lexicon/medical_dictionary.csv   owner dictionary (2026-12-20), 282 concepts / 1,557 rows
                                        (id,category,preferred_en,preferred_fa,variant,notes):
                                        stable concept ids and written variants; the build fails
                                        unless both dictionaries describe the same concepts
  data/lexicon/placement.csv            owner-approved placement of every dictionary row
                                        (decoder bias / text layer / unit / common / negation /
                                        ambiguous): only «دیکودر» rows may ever be biased
  data/lexicon/nursing_templates_fa.txt owner nursing-report templates (sanitized)
  data/corrections.toml, data/asr_corrections.toml  existing rule tables (their
                                        decisions win: a spoken form they already
                                        rewrite is never re-mapped here)

Every curation decision is written in this file (DECISIONS below) and explained
in docs/medical-dictionary-review.md. Deterministic: the same inputs give the
same output byte for byte. Run:

    python3 scripts/build_medical_lexicon.py            # writes data/medical_lexicon.toml
    python3 scripts/build_medical_lexicon.py --check    # fails if the file is stale
    python3 scripts/build_medical_lexicon.py --exclusions  # every excluded variant + reason (TSV)

Safety rules applied to every entry (project decisions, docs/medical-style-guide.md):
  * outputs are English clinical terms (2026-12-12), BID/TID/QID (D3), ASCII digits (D4);
  * nothing that carries a digit, a number word or a negation cue is rewritten or biased;
  * ISMP error-prone forms are never an output; as *inputs* only the unambiguous
    ones (qd, qod, b.i.d. ...) are normalized to the safe form;
  * everyday Persian words are never rewritten and never biased;
  * unit and dose-form words are never biased (v0.3.1): they are written only by the
    text layer, next to a number;
  * frequencies that carry a number are text-layer rules only (data/corrections.toml);
  * a Persian phrase the owner's templates write in Persian stays Persian;
  * deterministic rules only, no LLM.
"""
from __future__ import annotations

import csv
import re
import sys
import tomllib
import unicodedata
from collections import OrderedDict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CSV = ROOT / "data" / "lexicon" / "medical_dictionary.csv"
OWNER_CSV = ROOT / "data" / "lexicon" / "persian_english_medical_dictionary.csv"
PLACEMENT = ROOT / "data" / "lexicon" / "placement.csv"
TEMPLATES = ROOT / "data" / "lexicon" / "nursing_templates_fa.txt"
OUT = ROOT / "data" / "medical_lexicon.toml"
LEXICON_VERSION = "0.3.5+2026-12-29"

ZWNJ = "\u200c"

# --------------------------------------------------------------------------- text helpers


def canon(s: str) -> str:
    """Matching key: NFKC, Arabic letterforms -> Persian, ZWNJ/hyphen = space, one space."""
    s = unicodedata.normalize("NFKC", s)
    s = s.replace("ي", "ی").replace("ى", "ی").replace("ك", "ک").replace("ۀ", "ه")
    s = re.sub(r"[\u064B-\u065F\u0670]", "", s)  # harakat
    s = s.replace(ZWNJ, " ")
    return re.sub(r"\s+", " ", s).strip()


PERSIAN_DIGITS = str.maketrans("۰۱۲۳۴۵۶۷۸۹٠١٢٣٤٥٦٧٨٩", "01234567890123456789")

NUMBER_WORDS = {
    "صفر", "یک", "یه", "دو", "سه", "چهار", "پنج", "شش", "شیش", "هفت", "هشت", "نه", "ده",
    "یازده", "دوازده", "سیزده", "چهارده", "پانزده", "شانزده", "هفده", "هجده", "نوزده",
    "بیست", "سی", "چهل", "پنجاه", "شصت", "هفتاد", "هشتاد", "نود", "صد", "دویست", "سیصد",
    "هزار", "میلیون", "نیم", "نصف", "ربع", "اول", "دوم", "سوم",
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve", "half", "once", "twice",
}
# «سی» is 30 *and* the letter name C. It only counts as a number word outside a
# letter-name spelling (see is_letter_spelling).

NEGATION_CUES = {
    "نه", "نیست", "ندارد", "نداشت", "نشد", "عدم", "منفی", "بدون", "فاقد", "هیچ", "انکار", "رد",
    "no", "not", "without", "negative", "denies", "nil", "nothing", "absent",
}

# Persian letter names of the Latin alphabet, as a nurse says an abbreviation.
LETTER_NAMES = {
    "A": "ای", "B": "بی", "C": "سی", "D": "دی", "E": "ای", "F": "اف", "G": "جی", "H": "اچ",
    "I": "آی", "J": "جی", "K": "کی", "L": "ال", "M": "ام", "N": "ان", "O": "او", "P": "پی",
    "Q": "کیو", "R": "آر", "S": "اس", "T": "تی", "U": "یو", "V": "وی", "W": "دبلیو",
    "X": "ایکس", "Y": "وای", "Z": "زد",
}
LETTER_NAME_SET = set(LETTER_NAMES.values())


def is_letter_spelling(fa: str) -> bool:
    toks = canon(fa).split()
    return len(toks) >= 2 and all(t in LETTER_NAME_SET for t in toks)


def spell(acronym: str) -> str:
    return " ".join(LETTER_NAMES[c] for c in acronym)


def has_digit(s: str) -> bool:
    return bool(re.search(r"\d", s.translate(PERSIAN_DIGITS)))


def has_number(s: str) -> bool:
    if has_digit(s):
        return True
    toks = canon(s).lower().split()
    for i, t in enumerate(toks):
        if t not in NUMBER_WORDS:
            continue
        # «سی» next to another letter name is the letter C, not 30
        near = toks[max(0, i - 1):i] + toks[i + 1:i + 2]
        if t in LETTER_NAME_SET and any(n in LETTER_NAME_SET for n in near):
            continue
        return True
    return False


def has_negation(s: str) -> bool:
    toks = canon(s).lower().split()
    if any(t in NEGATION_CUES for t in toks):
        return True
    # Persian n-prefixed verbs / نمی‌ : «نمی کند», «ندارد»
    return any(re.match(r"^(نمی|نی|ن(?=[ادکشمی]))", t) and t not in ALLOWED_N_WORDS for t in toks)


# Words starting with ن that are not negated verbs.
ALLOWED_N_WORDS = {
    "نبض", "نوار", "نسبت", "نرمال", "نارسایی", "نیتروژن", "نوع", "نرخ", "نوزادان", "نمای",
    "نخاعی", "نشسته", "نیمه", "نرس", "نکروز", "ناشتا", "نشانه", "نشانه‌ها", "نسخه", "نورووسکولار",
    "نگه", "نگرانی", "نیاز", "نمره", "نظر", "ناحیه", "ناشناخته", "نامشخص", "نقص", "نکته",
}

# Everyday Persian words and phrases: never rewritten, never biased (rule_audit common_words
# plus the dictionary's everyday variants).
EVERYDAY_WORDS = set("""
صبح شب عصر روز هفته ماه سال ساله با بدون زن مرد خانم آقا خون قلبی ادراری تناسلی تنفسی عصبی
پوستی روانی گوارشی غدد نرمال درمان تشخیص علائم سابقه نسخه قطع ترخیص آزاد کرم گرم کیلو دانه
حبه نیم نصف نیمه قطره قرص بینی گوشی چشمی سرماخوردگی شکسته تولد اورژانس درمانگاه آزمایشگاه
پذیرش زنان زایمان کودکان اطفال اعصاب مددکاری مسکن اسپری فوری روزانه هرروز هفتگی ماهانه
سردرد اسهال یبوست ورم تورم کبودی بریدگی پارگی اضطراب نگرانی افسردگی وریدی عضلانی خوراکی
موضعی دهانی ریوی هوشیار اوره کلر فسفر مدر شب‌ها صبح‌ها عصرها
""".split())
EVERYDAY_PHRASES = {canon(x) for x in """
قبل از|بعد از|پس از|پیش از|همراه با|هر روز|هر ساعت|هر صبح|هر عصر|هر شب|موقع خواب|هنگام خواب
|قبل از خواب|قبل از غذا|قبل غذا|بعد از غذا|بعد غذا|پس از غذا|ورودی و خروجی|درد سر|درد شکم|درد سینه
|درد قفسه سینه|درد شکمی|تهوع استفراغ|وضعیت ایستاده|وضعیت خوابیده|نمای جانبی|شکایت از|شکایت دارد از
|شرح حال|تاریخ تولد|دستور دارو|آماده کردن|کنار گونه|روی پوست|عفونت خون|عفونت ریه|رقیق کننده خون
|قرص قند|قرص دیابت|غذای نرم|غذای معمولی|رژیم معمولی|رژیم نرم|فقط مایعات|رژیم مایعات|خارج کردن
|به دلخواه|به مقدار دلخواه|همین حالا|زیر زبان|مراقبت ویژه|مراقبت قلبی|سابقه بیماری|کلسترول بد|کلسترول خوب
""".replace("\n", "").split("|") if x.strip()}
EVERYDAY_WORDS = {canon(w) for w in EVERYDAY_WORDS}


def everyday(s: str) -> bool:
    s = canon(s)
    return s in EVERYDAY_WORDS or s in EVERYDAY_PHRASES


# --------------------------------------------------------------------------- decisions
#
# Per concept: output (what Sones types), which Persian forms are rewritten to it,
# extra spoken forms (Persian pronunciations), and which dictionary variants are
# excluded (with the review-doc problem code).  Anything not listed under "rewrite"
# is kept as dictated.  Codes: see docs/medical-dictionary-review.md.

D = OrderedDict()


def dec(cid, output, rewrite=(), spoken=(), latin=(), exclude=(), bias=None, merge_into=None, note=""):
    D[cid] = dict(output=output, rewrite=list(rewrite), spoken=list(spoken), latin=list(latin),
                  exclude=dict(exclude), bias=bias, merge_into=merge_into, note=note)


ISMP = "ISMP error-prone abbreviation"
AMB = "ambiguous abbreviation (several meanings in clinical text)"
LAY = "lay or broader term, not equivalent"
NOTEQ = "different clinical concept, not a synonym"
EVD = "everyday word: rewriting it would change ordinary Persian text"
NUM = "carries a number: never rewritten (dose/frequency safety)"
NEG = "carries a negation cue: never rewritten"

# time / frequency
dec("time_frequency_0001", "daily", latin=["qd", "QD", "q.d.", "q.d", "quaque die"],
    note="0002 merged here; qd/QD/q.d. (ISMP error-prone) are inputs only, always written «daily»; "
         "«روزی یکبار» / «روزی یک بار» → daily is a text-layer rule (owner decision 2026-12-21)")
dec("time_frequency_0002", "daily", merge_into="time_frequency_0001",
    exclude={"od": ISMP + " (OD = right eye)", "OD": ISMP + " (OD = right eye)", "o.d.": ISMP + " (OD = right eye)"})
dec("time_frequency_0003", "every other day", latin=["qod", "QOD", "q.o.d.", "q.o.d"])
dec("time_frequency_0004", "q1h", latin=["qh", "QH", "q.h.", "q.h"])
for i, n in zip(range(5, 11), (2, 3, 4, 6, 8, 12)):
    dec(f"time_frequency_{i:04d}", f"q{n}h",
        exclude={"دو بار در روز": "carries a number: the text layer writes q12h (data/corrections.toml, "
                                   "owner decision 2026-12-21); typed/spoken BID stays BID"} if n == 12 else {})
dec("time_frequency_0011", "BID", latin=["b.i.d.", "b.i.d", "BD", "bis in die"],
    exclude={"صبح و شب": LAY, "bid": "English word «bid»"})
dec("time_frequency_0012", "TID", latin=["t.i.d.", "t.i.d", "tid", "TDS", "ter in die"])
dec("time_frequency_0013", "QID", latin=["q.i.d.", "q.i.d", "qid", "quater in die"])
dec("time_frequency_0014", "at bedtime",
    exclude={"HS": ISMP + " (half-strength vs bedtime)", "hs": ISMP, "h.s.": ISMP})
dec("time_frequency_0015", "before meals",
    exclude={"ناشتا": "wrong concept: fasting (NPO), not before meals; «ناشتا» → NPO is a dangerous rule already"})
dec("time_frequency_0016", "after meals")
dec("time_frequency_0017", "PRN", rewrite=["در مواقع لزوم", "به هنگام نیاز"], spoken=["پی آر ان"],
    latin=["p.r.n.", "p.r.n", "prn"])
dec("time_frequency_0018", "ad lib", exclude={"آزاد": EVD, "freely": LAY})
dec("time_frequency_0019", "STAT", exclude={"now": NOTEQ, "urgent": NOTEQ + " (urgent ≠ STAT)"})
dec("time_frequency_0020", "every morning", exclude={"morning": NOTEQ + " (morning ≠ every morning)"})
dec("time_frequency_0021", "every evening", exclude={"evening": NOTEQ, "هر شب": NOTEQ + " (every night ≠ every evening)"})
dec("time_frequency_0022", "weekly")
dec("time_frequency_0023", "monthly")

# units / dose forms: Persian unit words stay as dictated (style guide §3); never rewritten
for cid, out in [("units_0024", "tablet"), ("units_0025", "capsule"), ("units_0026", "suppository"),
                 ("units_0027", "ointment"), ("units_0028", "cream"), ("units_0029", "solution"),
                 ("units_0030", "suspension"), ("units_0031", "syrup"), ("units_0032", "drop"),
                 ("units_0034", "mg"), ("units_0035", "mcg"), ("units_0036", "g"), ("units_0037", "kg"),
                 ("units_0040", "L"), ("units_0042", "mEq"), ("units_0044", "teaspoon"),
                 ("units_0045", "tablespoon"), ("units_0046", "ampoule"), ("units_0047", "vial"),
                 ("units_0048", "patch")]:
    dec(cid, out)
D["units_0035"]["exclude"] = {"µg": ISMP + " (µg misread as mg)", "ug": ISMP}
D["units_0034"]["exclude"] = {"mg.": "trailing period (style guide §3)"}
D["units_0044"]["exclude"] = {"۵ میلی‌لیتر": NUM + "; a volume, not a synonym"}
D["units_0045"]["exclude"] = {"۱۵ میلی‌لیتر": NUM + "; a volume, not a synonym"}
D["units_0028"]["exclude"] = {"کرم": EVD + " (cream / worm)"}
D["units_0036"]["exclude"] = {"گرم": EVD + " (gram / warm)", "g": "single letter"}
D["units_0040"]["exclude"] = {"L": "single letter", "l": "single letter"}
dec("units_0033", "one half", exclude={"ss": ISMP + " (ss misread as 55)", "½": "symbol, digit-like"})
dec("units_0038", "grain", exclude={"gr": ISMP + " (gr confused with gram)", "دانه": EVD})
dec("units_0039", "mL", exclude={"سی سی": "conflicts with units_0041 (cc); cc is ISMP-banned, a unit is never swapped (style guide §3)"})
dec("units_0041", "mL", merge_into="units_0039",
    exclude={"cc": ISMP + " (input left as dictated: a unit is never rewritten)", "سی سی": "see units_0039", "سی‌سی": "see units_0039"},
    note="cubic centimeter = milliliter; output never 'cc'")
dec("units_0043", "units", exclude={"U": ISMP + " (U misread as 0/4)", "u": ISMP, "IU": ISMP + " (IU misread as IV/10)"})

# routes
dec("route_0049", "PO", rewrite=["از راه دهان"], spoken=["پی او"], latin=["p.o.", "p.o"],
    exclude={"خوراکی": EVD + " (also «snack»)", "دهانی": EVD})
dec("route_0050", "IV", rewrite=["داخل وریدی", "تزریق وریدی"], latin=["i.v.", "i.v"], exclude={"وریدی": EVD + " (rule-audit common word)"})
dec("route_0051", "IM", rewrite=["داخل عضلانی", "تزریق عضلانی"], latin=["i.m.", "i.m"], exclude={"عضلانی": EVD, "im": "English «I'm» typed without apostrophe"})
dec("route_0052", "SC", rewrite=["تزریق زیرجلدی"],
    latin=["SQ", "subq", "subcu", "s.c."],
    note="SC: owner exception to ISMP 'subcut' (style guide §4). Bare «زیرجلدی» / «زیر پوستی» is "
         "written SC only next to a drug, dose or injection (src/processing/context.rs, v0.3.1): "
         "«آمفیزم زیر پوستی» stays Persian")
dec("route_0053", "intradermal", rewrite=["داخل جلدی"], exclude={"ID": AMB})
dec("route_0054", "SL", rewrite=["زیرزبانی"], exclude={"زیر زبان": EVD})
dec("route_0055", "rectal", rewrite=["از راه مقعد", "از راه رکتوم", "رکتال"],
    exclude={"PR": AMB + " (PR = pulse rate in the owner's templates)", "شیاف مقعدی": NOTEQ + " (a dose form)"})
dec("route_0056", "vaginal", rewrite=["از راه واژن", "واژینال"], exclude={"PV": AMB})
dec("route_0057", "inhalation", rewrite=["استنشاقی"], exclude={"اسپری": EVD, "نبولایزر": NOTEQ + " (a device)", "INH": AMB + " (isoniazid)"})
dec("route_0058", "topical", exclude={"موضعی": EVD + " (also «local», e.g. local anesthesia)", "TOP": EVD, "top": EVD})
dec("route_0059", "transdermal", rewrite=["تراپوستی", "از راه پوست"], exclude={"TD": AMB})
dec("route_0060", "intrathecal", rewrite=["داخل نخاعی", "اینتراتکال"], exclude={"IT": AMB})
dec("route_0061", "intra-arterial", rewrite=["داخل شریانی"], exclude={"IA": AMB})
dec("route_0062", "NG tube", rewrite=["لوله بینی معدی", "لوله بینی-معدی"], spoken=["ان جی تیوب"])
dec("route_0063", "OG tube", rewrite=["لوله دهانی معدی", "لوله دهانی-معدی"], spoken=["او جی تیوب"])
dec("route_0064", "ETT", rewrite=["لوله تراشه", "لوله داخل تراشه"], exclude={"اینتوبه": NOTEQ + " (a procedure/state)", "ET": AMB})
dec("route_0065", "buccal", rewrite=["باکال"])
dec("route_0066", "ophthalmic")
dec("route_0067", "otic")
dec("route_0068", "nasal", exclude={"بینی": EVD})

# vital signs
dec("vital_signs_0069", "V/S", rewrite=["ساین‌های حیاتی"], exclude={"VS": AMB + " (versus)"})
dec("vital_signs_0070", "TPR", rewrite=["حرارت نبض تنفس"])
dec("vital_signs_0071", "BP", latin=["B/P", "B.P."])
dec("vital_signs_0072", "HR")
dec("vital_signs_0073", "RR", rewrite=["فرکانس تنفس"], spoken=["آر آر"])
dec("vital_signs_0074", "SpO2", spoken=["اس پی او تو"], latin=["SPO2", "SPo2", "spo2", "Spo2"],
    exclude={"SaO2": NOTEQ + " (arterial saturation, from a blood gas, is not pulse oximetry)", "O2 sat": "digit variant; left as dictated",
             "پی او تو": NOTEQ + " (PO2 = partial pressure of oxygen, a blood-gas value; kept as dictated, v0.3.1)"})
dec("vital_signs_0075", "BMI", rewrite=["شاخص توده بدنی"], spoken=["بی ام آی"])
dec("vital_signs_0076", "ECG", rewrite=["الکتروکاردیوگرام"], latin=["EKG"])
dec("vital_signs_0077", "EEG", rewrite=["نوار مغز", "الکتروانسفالوگرام"], spoken=["ای ای جی"])
dec("vital_signs_0078", "CXR", merge_into="radiology_0247")
dec("vital_signs_0079", "CT", rewrite=["سی تی"], spoken=[], note="«سی تی اسکن» → CT scan via its own spelling")
dec("vital_signs_0080", "MRI", rewrite=["تصویربرداری تشدید مغناطیسی"], spoken=["ام آر آی"])
dec("vital_signs_0081", "ultrasound", rewrite=["اولتراسوند"], exclude={"US": AMB + " (also the word «us»)", "U/S": AMB})
dec("vital_signs_0082", "ABG", rewrite=["گازهای خون شریانی"])

# diet
dec("diet_0083", "NPO", latin=["N.P.O.", "npo"],
    exclude={"ناشتا": "existing dangerous rule (never applied): fasting ≠ nothing by mouth in every context",
             "هیچ چیز از دهان": NEG, "ناشتا / هیچ چیز از راه دهان": NEG})
dec("diet_0084", "I&O", rewrite=["جذب و دفع"], exclude={"ورودی و خروجی": EVD})
for cid, out in [("diet_0085", "liquids only"), ("diet_0086", "soft diet"), ("diet_0087", "regular diet"),
                 ("diet_0088", "diabetic diet"), ("diet_0089", "low sodium"), ("diet_0090", "low fat")]:
    dec(cid, out, note="diet names stay Persian in the owner's templates")
dec("diet_0091", "TPN", rewrite=["تغذیه کامل وریدی"], spoken=["تی پی ان"])
dec("diet_0092", "PPN", rewrite=["تغذیه محیطی وریدی"])
dec("diet_0093", "tube feeding", rewrite=["تغذیه لوله‌ای", "تغذیه از راه لوله"], exclude={"تغذیه از راه NG": "mixed-script variant"})

# misc: almost all everyday words or single letters
for cid, out in [("misc_0094", "with"), ("misc_0095", "without"), ("misc_0096", "before"), ("misc_0097", "after"),
                 ("misc_0099", "tender loving care"), ("misc_0101", "prepare"), ("misc_0102", "female"),
                 ("misc_0103", "male"), ("misc_0104", "date of birth"), ("misc_0105", "years old"),
                 ("misc_0110", "morning"), ("misc_0111", "afternoon / evening"), ("misc_0112", "complaint of"),
                 ("misc_0113", "status post"), ("misc_0114", "rule out"), ("misc_0115", "history of"),
                 ("misc_0116", "as tolerated")]:
    dec(cid, out)
for cid, vs in [("misc_0094", ["c", "c̄"]), ("misc_0095", ["s", "s̄", "بدون", "فاقد"]), ("misc_0096", ["a", "ā"]),
                ("misc_0097", ["p", "p̄"]), ("misc_0102", ["F", "♀"]), ("misc_0103", ["M", "♂"])]:
    D[cid]["exclude"] = {v: "single letter / symbol" if len(v) <= 2 else NEG for v in vs}
D["misc_0113"]["exclude"] = {"پس از": "conflicts with misc_0097 (after); everyday", "بعد از عمل": NOTEQ}
D["misc_0114"]["exclude"] = {"رد تشخیص": NEG + " («رد»)", "رد کردن": NEG}
D["misc_0110"]["exclude"] = {"AM": AMB, "صبح": EVD + "; conflicts with time_frequency_0020"}
D["misc_0111"]["exclude"] = {"PM": AMB, "شب": EVD, "عصر": EVD + "; conflicts with time_frequency_0021"}
dec("misc_0098", "discontinue / discharge",
    exclude={"DC": ISMP + " (discontinue vs discharge)", "D/C": ISMP, "D.C.": ISMP, "قطع": EVD, "ترخیص": EVD})
dec("misc_0100", "EUA", rewrite=["معاینه تحت بیهوشی", "معاینه زیر بیهوشی"])
dec("misc_0106", "WNL", rewrite=["در محدوده طبیعی"], exclude={"نرمال": EVD + " (normal ≠ within normal limits)"})
dec("misc_0107", "no acute distress", exclude={"بدون دیسترس": NEG, "بدون دیسترس حاد": NEG})
dec("misc_0108", "dyspnea", rewrite=["تنگی نفس", "کوتاهی نفس"], exclude={"SOB": AMB + " (also an insult)"})
dec("misc_0109", "no known allergies",
    exclude={"بدون آلرژی": NEG, "بدون حساسیت دارویی": NEG, "بدون آلرژی شناخته‌شده": NEG, "NKA": "kept as dictated"})
dec("misc_0117", "KVO", rewrite=["باز نگه داشتن ورید"])

# departments
dec("department_0118", "OR", rewrite=["اتاق جراحی"], exclude={"theatre": EVD})
dec("department_0119", "recovery room", rewrite=["اتاق ریکاوری"], exclude={"RR": AMB + " (RR = respiratory rate)"})
dec("department_0120", "ICU", rewrite=["بخش مراقبت‌های ویژه"], exclude={"مراقبت ویژه": LAY + " (intensive care in general)"})
dec("department_0121", "CCU", rewrite=["بخش مراقبت‌های قلبی"], exclude={"مراقبت قلبی": LAY})
dec("department_0122", "NICU", rewrite=["بخش مراقبت ویژه نوزادان"], spoken=["ان آی سی یو"])
dec("department_0123", "PICU", rewrite=["بخش مراقبت ویژه اطفال"], spoken=["پی آی سی یو"])
dec("department_0124", "emergency department", exclude={"ER": AMB, "ED": AMB + " (erectile dysfunction)", "اورژانس": EVD})
for cid, out in [("department_0125", "outpatient department"), ("department_0126", "laboratory"),
                 ("department_0127", "radiology"), ("department_0128", "medical records"),
                 ("department_0129", "pediatrics"), ("department_0130", "OB/GYN"), ("department_0131", "ENT"),
                 ("department_0133", "orthopedics"), ("department_0134", "neurology"),
                 ("department_0135", "psychiatry"), ("department_0136", "social service"),
                 ("department_0137", "physical therapy"), ("department_0138", "occupational therapy"),
                 ("department_0139", "respiratory therapy"), ("department_0140", "central supply"),
                 ("department_0141", "admitting and discharge")]:
    dec(cid, out, note="department names stay Persian (templates write «در بخش ___»)")
D["department_0128"]["exclude"] = {"MR": AMB + " (mitral regurgitation)"}
D["department_0135"]["exclude"] = {"NP": AMB + " (nurse practitioner)"}
D["department_0136"]["exclude"] = {"SS": AMB, "SW": AMB}
D["department_0137"]["exclude"] = {"PT": AMB + " (PT = prothrombin time, lab_0209)"}
D["department_0130"]["exclude"] = {"زنان": EVD, "زایمان": EVD}
D["department_0134"]["exclude"] = {"Neuro": "conflicts with anatomy_0278", "اعصاب": EVD}
D["department_0135"]["exclude"] = {"Psych": "conflicts with anatomy_0282", "NP": AMB}
D["department_0125"]["exclude"] = {"درمانگاه": EVD}
dec("department_0132", "genitourinary", merge_into="anatomy_0276")

# diagnoses
dec("diagnosis_0142", "CVD", rewrite=["بیماری قلبی عروقی", "بیماری قلبی-عروقی", "بیماری‌های قلبی عروقی"])
dec("diagnosis_0143", "CHF", rewrite=["نارسایی احتقانی قلب"], exclude={"HF": "kept: existing opt-in rule «نارسایی قلبی» → HF", "نارسایی قلبی": "existing opt-in rule (→ HF)"})
dec("diagnosis_0144", "CAD", rewrite=["بیماری عروق کرونر", "بیماری عروق کرونر قلب", "بیماری کرونری"], exclude={"CHD": "synonym kept as dictated"})
dec("diagnosis_0145", "MI", rewrite=["انفارکتوس میوکارد", "حمله قلبی"],
    exclude={"STEMI": NOTEQ + " (a subtype)", "NSTEMI": NOTEQ + " (a subtype)", "AMI": "kept as dictated"})
dec("diagnosis_0146", "CVA", rewrite=["حادثه عروقی مغز"])
dec("diagnosis_0147", "TIA", rewrite=["حمله ایسکمیک گذرا"], spoken=["تی آی ای"])
dec("diagnosis_0148", "COPD", rewrite=["بیماری انسدادی مزمن ریه"], exclude={"COLD": "obsolete synonym"})
dec("diagnosis_0149", "URI", rewrite=["عفونت دستگاه تنفسی فوقانی", "عفونت تنفسی فوقانی"], exclude={"سرماخوردگی": LAY + " (common cold)"})
dec("diagnosis_0150", "UTI", rewrite=["عفونت ادراری", "عفونت مجاری ادراری"], spoken=["یو تی آی"])
dec("diagnosis_0151", "cancer", rewrite=["سرطان"], exclude={"Ca": AMB + " (Ca = calcium)", "CA": AMB, "Ca.": AMB, "کارسینوم": NOTEQ + " (carcinoma is a subtype)", "بدخیمی": LAY})
dec("diagnosis_0152", "osteoarthritis", rewrite=["استئوآرتریت", "آرتروز"], exclude={"OA": AMB})
dec("diagnosis_0153", "rheumatoid arthritis", rewrite=["آرتریت روماتوئید"], exclude={"RA": AMB + " (right atrium)", "روماتیسم مفصلی": LAY})
dec("diagnosis_0154", "diabetes mellitus", rewrite=["دیابت قندی", "مرض قند"],
    exclude={"DM1": NOTEQ + " (type 1)", "DM2": NOTEQ + " (type 2)", "T1DM": NOTEQ, "T2DM": NOTEQ, "دیابت": "existing rule (→ diabetes)"})
dec("diagnosis_0155", "HTN", rewrite=["هیپرتانسیون", "پرفشاری خون"],
    exclude={"فشار خون بالا": "a finding, not a diagnosis: never infer a diagnosis from a measurement", "HT": AMB})
dec("diagnosis_0156", "hyperlipidemia", exclude={"چربی خون بالا": "a finding, not a diagnosis", "دیس‌لیپیدمی": NOTEQ})
dec("diagnosis_0157", "CKD", rewrite=["بیماری مزمن کلیه", "نارسایی مزمن کلیه"], exclude={"CRF": AMB})
dec("diagnosis_0158", "ESRD", rewrite=["نارسایی انتهایی کلیه"], exclude={"دیالیزی": LAY})
dec("diagnosis_0159", "GERD", rewrite=["ریفلاکس معده به مری", "رفلاکس معده به مری"],
    exclude={"رفلاکس": LAY, "سوزش سر دل": LAY + " (heartburn)", "رفلاکس معده": LAY})
dec("diagnosis_0160", "IBS", rewrite=["سندرم روده تحریک‌پذیر", "سندرم روده تحریک پذیر"])
dec("diagnosis_0161", "IBD", rewrite=["بیماری التهابی روده"], exclude={"Crohn": NOTEQ + " (a subtype)", "ulcerative colitis": NOTEQ, "کرون": NOTEQ, "کولیت اولسراتیو": NOTEQ})
dec("diagnosis_0162", "pulmonary embolism", rewrite=["آمبولی ریه", "آمبولی پولمونری"],
    exclude={"PE": AMB + " (PE = physical examination, history_0197)"})
dec("diagnosis_0163", "DVT", rewrite=["ترومبوز ورید عمقی", "لخته در ورید عمقی"])
dec("diagnosis_0164", "AF", rewrite=["فیبریلاسیون دهلیزی"])
dec("diagnosis_0165", "arteriosclerotic heart disease", rewrite=["بیماری تصلب شرایین قلب"], exclude={"ASHD": "kept as dictated"})
dec("diagnosis_0166", "FUO", rewrite=["تب با منشأ ناشناخته", "تب با علت نامشخص", "تب ناشناخته"])
dec("diagnosis_0167", "sepsis", rewrite=["سپسیس", "سپتی‌سمی"], exclude={"SIRS": NOTEQ, "عفونت خون": LAY})
dec("diagnosis_0168", "pneumonia", rewrite=["پنومونی", "ذات‌الریه"], exclude={"عفونت ریه": LAY})
dec("diagnosis_0169", "asthma", rewrite=["آسم"], exclude={"RAD": AMB, "بیماری راه‌های هوایی": LAY})
dec("diagnosis_0170", "anemia", rewrite=["کم‌خونی", "کم خونی", "آنمی"])
dec("diagnosis_0171", "hypothyroidism", rewrite=["کم‌کاری تیروئید", "کم کاری تیروئید", "هیپوتیروئیدی"])
dec("diagnosis_0172", "hyperthyroidism", rewrite=["پرکاری تیروئید", "هیپرتیروئیدی"])
dec("diagnosis_0173", "depression", exclude={"MDD": NOTEQ, "افسردگی": EVD})
dec("diagnosis_0174", "anxiety", exclude={"GAD": NOTEQ, "اضطراب": EVD})
dec("diagnosis_0175", "fracture", exclude={"شکستگی": "existing opt-in rule (→ Fx)", "شکسته": EVD})
dec("diagnosis_0176", "contusion", rewrite=["کوفتگی"], exclude={"کبودی": EVD})
dec("diagnosis_0177", "laceration", exclude={"پارگی": EVD, "بریدگی": EVD})
dec("diagnosis_0178", "abdominal pain")
dec("diagnosis_0179", "chest pain", exclude={"CP": AMB + " (cerebral palsy)"})
dec("diagnosis_0180", "headache", exclude={"HA": AMB})
dec("diagnosis_0181", "N&V")
dec("diagnosis_0182", "diarrhea")
dec("diagnosis_0183", "constipation")
dec("diagnosis_0184", "edema", rewrite=["ادم"])

# history
dec("history_0185", "chief complaint", exclude={"CC": AMB + " (cc = cubic centimeter)", "c/c": AMB})
dec("history_0186", "HPI", rewrite=["شرح حال بیماری فعلی", "شرح حال فعلی"], exclude={"PI": AMB})
dec("history_0187", "PMH", rewrite=["سابقه پزشکی گذشته"], exclude={"PH": AMB + " (pH)", "سابقه بیماری": EVD})
dec("history_0188", "PSH")
dec("history_0189", "family history", exclude={"FH": AMB})
dec("history_0190", "social history", exclude={"SH": AMB})
dec("history_0191", "ROS", rewrite=["بررسی سیستم‌ها"], exclude={"SR": AMB + " (SR = sedimentation rate, lab_0208)"})
dec("history_0192", "Rx", exclude={"recipe": "obsolete Latin; English word", "نسخه": EVD})
dec("history_0193", "Dx", exclude={"تشخیص": EVD + " (templates: «تشخیص پرستاری»)"})
dec("history_0194", "history")
dec("history_0195", "symptoms")
dec("history_0196", "treatment")
dec("history_0197", "physical examination", exclude={"PE": AMB + " (PE = pulmonary embolism)"})
dec("history_0198", "HEENT", rewrite=["سر چشم گوش بینی حلق"])
dec("history_0199", "percussion and auscultation", exclude={"A&P": AMB + " (assessment and plan)"})
dec("history_0200", "murmur", rewrite=["سوفل", "سوفل قلبی"], exclude={"m": "single letter"})
dec("history_0201", "alert and oriented", exclude={"AAOx3": NUM})

# laboratory
dec("lab_0202", "CBC", rewrite=["شمارش کامل خون"])
dec("lab_0203", "RBC", rewrite=["گلبول قرمز", "اریتروسیت"], spoken=["آر بی سی"])
dec("lab_0204", "WBC", rewrite=["گلبول سفید", "لکوسیت"], spoken=["دبلیو بی سی"])
dec("lab_0205", "Hb", latin=["Hgb"], exclude={"هموگلوبین": "existing opt-in rule (→ Hb)"})
dec("lab_0206", "Hct", exclude={"HCT": ISMP + " (HCT = hydrochlorothiazide)", "هماتوکریت": "existing opt-in rule (→ Hct)"})
dec("lab_0207", "PLT", rewrite=["شمارش پلاکت"], exclude={"پلاکت": "existing opt-in rule (→ PLT)"})
dec("lab_0208", "ESR", rewrite=["سرعت رسوب", "سرعت رسوب گلبول قرمز"], spoken=["ای اس آر"], exclude={"SR": AMB})
dec("lab_0209", "PT", rewrite=["زمان پروترومبین"])
dec("lab_0210", "PTT", rewrite=["زمان ترومبوپلاستین نسبی"], exclude={"زمان PTT": "mixed-script variant"})
dec("lab_0211", "INR", rewrite=["نسبت نرمال شده بین‌المللی"])
dec("lab_0212", "FBS", rewrite=["قند ناشتا"], exclude={"FBG": "synonym kept as dictated", "FPG": "synonym kept as dictated"})
dec("lab_0213", "RBS", rewrite=["قند خون تصادفی", "قند تصادفی"])
dec("lab_0214", "HbA1c", rewrite=["هموگلوبین گلیکوزیله"], latin=["hba1c", "HBA1C"], exclude={"A1C": "kept as dictated", "A1c": "kept as dictated"})
dec("lab_0215", "GTT", rewrite=["تست تحمل گلوکز"], exclude={"gtt": "case conflict with gtt (drops)"})
dec("lab_0216", "BUN", rewrite=["نیتروژن اوره خون"], exclude={"اوره": NOTEQ + " (urea ≠ BUN)", "urea": NOTEQ})
dec("lab_0217", "Cr", exclude={"کراتینین": "existing opt-in rule (→ Cr)", "Creat": "kept"})
dec("lab_0218", "eGFR", rewrite=["نرخ تخمینی فیلتراسیون گلومرولی"], exclude={"GFR": NOTEQ + " (measured, not estimated)"})
for cid, out in [("lab_0219", "Na"), ("lab_0220", "K"), ("lab_0222", "Ca"), ("lab_0223", "Mg")]:
    dec(cid, out, note="existing opt-in rules (context_dependent) kept")
D["lab_0222"]["exclude"] = {"Ca": "conflicts with diagnosis_0151 in the dictionary; Ca = calcium only"}
D["lab_0223"]["exclude"] = {"Mg": "never re-cased to mg (style guide §3)"}
D["lab_0220"]["exclude"] = {"K": "single letter"}
dec("lab_0221", "Cl", exclude={"کلر": EVD + " (chlorine)"})
dec("lab_0224", "phosphorus", exclude={"P": "single letter", "فسفر": EVD})
dec("lab_0225", "AST", rewrite=["آسپارتات آمینوترانسفراز"], spoken=["ای اس تی"], latin=["SGOT"])
dec("lab_0226", "ALT", rewrite=["آلانین آمینوترانسفراز"], spoken=["ای ال تی"], latin=["SGPT"])
dec("lab_0227", "ALP", rewrite=["آلکالین فسفاتاز"])
dec("lab_0228", "bilirubin", rewrite=["بیلی روبین", "بیلی‌روبین"], exclude={"TBil": NOTEQ, "DBil": NOTEQ, "total bilirubin": NOTEQ, "direct bilirubin": NOTEQ})
dec("lab_0229", "albumin", rewrite=["آلبومین"])
dec("lab_0230", "total protein", rewrite=["پروتئین تام"])
dec("lab_0231", "cholesterol", rewrite=["کلسترول"])
dec("lab_0232", "LDL", spoken=["ال دی ال"], exclude={"کلسترول بد": LAY})
dec("lab_0233", "HDL", spoken=["اچ دی ال"], exclude={"کلسترول خوب": LAY})
dec("lab_0234", "triglycerides", rewrite=["تری گلیسرید", "تری‌گلیسرید"])
dec("lab_0235", "TSH", rewrite=["هورمون محرک تیروئید"], spoken=["تی اس اچ"])
dec("lab_0236", "T4", exclude={"FT4": NOTEQ + " (free T4)", "free T4": NOTEQ})
dec("lab_0237", "T3", rewrite=["تری‌یدوتیرونین"], exclude={"FT3": NOTEQ + " (free T3)", "free T3": NOTEQ})
dec("lab_0238", "BNP", spoken=["بی ان پی"], exclude={"NT-proBNP": NOTEQ, "پپتید ناتریورتیک نوع B": "mixed-script variant"})
dec("lab_0239", "troponin", rewrite=["تروپونین قلبی"], exclude={"cTnI": NOTEQ, "cTnT": NOTEQ})
dec("lab_0240", "CK", rewrite=["کراتین کیناز"], spoken=["سی پی کی"])
dec("lab_0241", "C&S", rewrite=["کشت و حساسیت", "کشت و آنتی‌بیوگرام"])
dec("lab_0242", "AFB", rewrite=["باسیل اسید فست"], exclude={"اسمیر سل": NOTEQ + " (a smear test)", "tuberculosis smear": NOTEQ})
dec("lab_0243", "PCR", rewrite=["واکنش زنجیره‌ای پلیمراز"], spoken=["پی سی آر"])
dec("lab_0244", "HIV", rewrite=["ویروس نقص ایمنی"], spoken=["اچ آی وی"])
dec("lab_0245", "HBsAg", exclude={"آنتی‌ژن سطحی هپاتیت B": "mixed-script variant"})
dec("lab_0246", "anti-HCV", exclude={"آنتی HCV": "mixed-script variant", "آنتی‌بادی هپاتیت C": "mixed-script variant"})

# radiology
dec("radiology_0247", "CXR", rewrite=["رادیوگرافی قفسه سینه", "عکس قفسه سینه", "عکس ریه"], note="vital_signs_0078 merged here")
dec("radiology_0248", "KUB", rewrite=["رادیوگرافی کلیه حالب مثانه"], spoken=["کی یو بی"])
dec("radiology_0249", "IVP", rewrite=["پیلوگرافی وریدی"])
dec("radiology_0250", "barium enema", rewrite=["تنقیه باریم"], exclude={"BE": AMB, "B.E.": AMB})
dec("radiology_0251", "upper GI series", rewrite=["سری گوارشی فوقانی", "سری دستگاه گوارش فوقانی"], exclude={"GIS": AMB})
dec("radiology_0252", "gallbladder series", rewrite=["سری کیسه صفرا"], exclude={"GBS": AMB + " (Guillain-Barré syndrome, group B strep)"})
dec("radiology_0253", "CTA", rewrite=["آنژیوگرافی سی تی", "آنژیوگرافی سی‌تی"])
dec("radiology_0254", "MRA", rewrite=["آنژیوگرافی ام آر", "آنژیوگرافی ام‌آر"])
dec("radiology_0255", "echocardiography", rewrite=["اکوکاردیوگرافی", "اکو قلب"], exclude={"TTE": NOTEQ + " (a specific approach)"})
dec("radiology_0256", "TEE", rewrite=["اکو از راه مری", "اکو مری"])
for cid, out in [("radiology_0257", "upright position"), ("radiology_0258", "decubitus position"),
                 ("radiology_0259", "PA view"), ("radiology_0260", "AP view"), ("radiology_0261", "lateral view")]:
    dec(cid, out, note="positions stay as dictated (everyday words; PA/AP ambiguous)")

# drug classes
dec("drug_class_0262", "antibiotic", rewrite=["آنتی بیوتیک", "آنتی‌بیوتیک"])
dec("drug_class_0263", "analgesic", rewrite=["ضد درد"], exclude={"مسکن": EVD + " (also «housing»)"})
dec("drug_class_0264", "antipyretic", rewrite=["ضد تب", "کاهنده تب"])
dec("drug_class_0265", "antihypertensive", rewrite=["کاهنده فشار"])
dec("drug_class_0266", "anticoagulant", rewrite=["ضد انعقاد"])
dec("drug_class_0267", "antiplatelet", rewrite=["ضد پلاکت"])
dec("drug_class_0268", "diuretic", rewrite=["ادرارآور"], exclude={"مدر": "short word, kept as dictated"})
dec("drug_class_0269", "bronchodilator", rewrite=["گشادکننده برونش"], exclude={"اسپری تنفسی": LAY})
dec("drug_class_0270", "corticosteroid", rewrite=["کورتیکواستروئید", "کورتون"])
dec("drug_class_0271", "insulin", rewrite=["انسولین"])
dec("drug_class_0272", "oral hypoglycemic")

# anatomy / systems: adjectives are everyday Persian; nothing rewritten
for cid, out in [("anatomy_0273", "cardiovascular"), ("anatomy_0274", "respiratory"), ("anatomy_0275", "GI"),
                 ("anatomy_0276", "genitourinary"), ("anatomy_0277", "musculoskeletal"),
                 ("anatomy_0278", "neurological"), ("anatomy_0279", "endocrine"),
                 ("anatomy_0280", "hematologic"), ("anatomy_0281", "dermatologic"), ("anatomy_0282", "psychiatric")]:
    dec(cid, out)
D["anatomy_0278"]["exclude"] = {"CNS": NOTEQ + " (central nervous system only)"}
D["anatomy_0280"]["exclude"] = {"خون": EVD}
D["anatomy_0276"]["note"] = "department_0132 merged here"

# --------------------------------------------------------------------------- template terms
# Words the owner's nursing templates use.  `output` is how the template writes
# it.  Persian outputs are typed as Persian (bias only); Latin outputs are what
# a nurse's spoken form is rewritten to.
TEMPLATE_TERMS = [
    # id, category, output, spoken forms (rewritten when output is Latin), bias
    ("tpl_pr", "vital_signs", "PR", ["پی آر"], True, "pulse rate («PR:» in the vital-sign line)"),
    ("tpl_iv_line", "nursing", "IV-Line", ["آی وی لاین"], True, "IV line («IV-Line سایز ___»)"),
    ("tpl_bg", "lab", "BG", ["بی جی"], True, "blood group («CBC لخته BG PT PTT»)"),
    ("tpl_oob", "nursing", "OOB", ["او او بی"], True, "out of bed («بیمار OOB با کمک»)"),
    ("tpl_bed_side_up", "nursing", "Bed Side Up", ["بد ساید آپ", "بدساید آپ"], True, "bed side rails up"),
    ("tpl_isbar", "nursing", "ISBAR", ["آیزبار", "ای اس بی ای آر"], True, "handover method («به روش ISBAR»)"),
    ("tpl_smart", "nursing", "پروتکل SMART", ["پروتکل اسمارت"], True, "discharge teaching («پروتکل SMART»)"),
    ("tpl_morse", "nursing", "مورس", ["مورس"], True, "Morse fall scale; templates write both «مقیاس Morse» and «معیار مورس»"),
    ("tpl_braden", "nursing", "برادن", ["برادن"], True, "Braden scale; templates write «مقیاس Braden» and «معیار برادن»"),
    ("tpl_bedside", "nursing", "بدساید", ["بدساید", "بد ساید"], True, "«بدساید دو طرفه بالا»"),
    ("tpl_nurse_call", "nursing", "نرس کال", ["نرس کال"], True, "nurse call"),
    ("tpl_client", "nursing", "مددجو", ["مددجو"], True, "the patient (nursing register)"),
    ("tpl_phlebitis", "nursing", "فلبیت", ["فلبیت"], True, "phlebitis («فلبیت و قرمزی ندارد»)"),
    ("tpl_angiocath", "nursing", "آنژیوکت", ["آنژیوکت"], True, "IV cannula"),
    ("tpl_diuresis", "nursing", "دیورز", ["دیورز"], True, "diuresis («دیورز مثبت»)"),
    ("tpl_defecation", "nursing", "دیفیکیشن", ["دیفیکیشن"], True, "defecation («دیفیکیشن مثبت»)"),
    ("tpl_turgor", "nursing", "تورگور پوستی", ["تورگور پوستی", "تورگور"], True, "skin turgor"),
    ("tpl_ecchymosis", "nursing", "اکیموز", ["اکیموز"], True, "ecchymosis"),
    ("tpl_neurovascular", "nursing", "نورووسکولار", ["نورووسکولار"], True, "neurovascular check"),
    ("tpl_cap_refill", "nursing", "زمان پرشدگی مویرگی", ["زمان پرشدگی مویرگی", "پرشدگی مویرگی"], True, "capillary refill time"),
    ("tpl_splinting", "nursing", "آتل‌بندی", ["آتل‌بندی", "آتل بندی"], True, "splinting"),
    ("tpl_traction", "nursing", "تراکشن", ["تراکشن"], True, "traction"),
    ("tpl_varicose_stockings", "nursing", "جوراب واریس", ["جوراب واریس"], True, "compression stockings"),
    ("tpl_hemodynamic", "nursing", "همودینامیک", ["همودینامیک"], True, "hemodynamics"),
    ("tpl_med_reconciliation", "nursing", "تلفیق دارویی", ["تلفیق دارویی"], True, "medication reconciliation"),
    ("tpl_falling", "nursing", "فالینگ", ["فالینگ"], True, "fall risk («ارزیابی خطر فالینگ»)"),
    ("tpl_id_band", "nursing", "دستبند شناسایی", ["دستبند شناسایی"], True, "patient ID band"),
    ("tpl_patient_rights", "nursing", "منشور حقوق بیمار", ["منشور حقوق بیمار"], True, "patient rights charter"),
    ("tpl_dressing", "nursing", "پانسمان", ["پانسمان"], True, "existing rule rewrites to «dressing»"),
    ("tpl_pressure_injury", "nursing", "زخم فشاری", ["زخم فشاری", "زخم بستر"], True, "existing rule rewrites to «pressure injury»"),
    ("tpl_oriented", "nursing", "آگاه به زمان و مکان", ["آگاه به زمان و مکان"], True, "oriented to time and place"),
    ("tpl_spontaneous_breathing", "nursing", "تنفس خود به خودی", ["تنفس خود به خودی"], True, "spontaneous breathing"),
    ("tpl_semi_fowler", "nursing", "پوزیشن نیمه نشسته", ["پوزیشن نیمه نشسته"], True, "semi-Fowler position"),
    ("vital_signs_0079_scan", "radiology", "CT scan", ["سی تی اسکن"], True, "split from vital_signs_0079: «سی تی اسکن» → CT scan (dictionary preferred_fa «سی‌تی اسکن»)"),
    ("tpl_nursing_dx", "nursing", "تشخیص پرستاری", ["تشخیص پرستاری"], False, "nursing diagnosis (common words; not biased)"),
]

# --------------------------------------------------------------------------- vocabulary (v0.3.5)
# Common ward drugs (owner request 2026-12-29: a larger vocabulary with the
# pronunciations and spellings nurses actually use). The owner's nursing
# reports write drug names in Persian («داروی مورفین 4 میلی‌گرم», «انوکساپارین
# 40 میلی‌گرم SC daily»: tests/nursing_benchmark.rs), so the output is the
# usual Persian spelling (the first form): the decoder is biased toward it
# and the other spellings of the same drug are rewritten to it. Every form
# is a spelling or pronunciation of that one drug, never a brand, a class or
# an everyday word; the INN is kept in the note.
VOCAB_TERMS = [
    # id, INN (note only), spoken forms (first = the usual Persian spelling = output)
    ("drug_enoxaparin", "enoxaparin", ["انوکساپارین", "انوکسپارین", "انوکزاپارین"]),
    ("drug_morphine", "morphine", ["مورفین", "مرفین"]),
    ("drug_pethidine", "pethidine", ["پتیدین", "پثیدین"]),
    ("drug_ketorolac", "ketorolac", ["کتورولاک", "کترولاک"]),
    ("drug_pantoprazole", "pantoprazole", ["پنتوپرازول", "پانتوپرازول"]),
    ("drug_omeprazole", "omeprazole", ["امپرازول", "اومپرازول"]),
    ("drug_ranitidine", "ranitidine", ["رانیتیدین"]),
    ("drug_ceftriaxone", "ceftriaxone", ["سفتریاکسون", "سفتریاکسن"]),
    ("drug_vancomycin", "vancomycin", ["ونکومایسین", "وانکومایسین"]),
    ("drug_meropenem", "meropenem", ["مروپنم"]),
    ("drug_metronidazole", "metronidazole", ["مترونیدازول"]),
    ("drug_ampicillin", "ampicillin", ["آمپی سیلین"]),
    ("drug_gentamicin", "gentamicin", ["جنتامایسین", "جنتامیسین"]),
    ("drug_clindamycin", "clindamycin", ["کلیندامایسین", "کلیندامیسین"]),
    ("drug_ciprofloxacin", "ciprofloxacin", ["سیپروفلوکساسین"]),
    ("drug_furosemide", "furosemide", ["فوروزماید", "فورزماید", "فوروسماید"]),
    ("drug_nitroglycerin", "nitroglycerin", ["نیتروگلیسرین", "نیتروگلیسیرین"]),
    ("drug_digoxin", "digoxin", ["دیگوکسین"]),
    ("drug_amiodarone", "amiodarone", ["آمیودارون", "آمیدارون"]),
    ("drug_atorvastatin", "atorvastatin", ["آتورواستاتین"]),
    ("drug_clopidogrel", "clopidogrel", ["کلوپیدوگرل", "کلوپیدگرل"]),
    ("drug_losartan", "losartan", ["لوزارتان", "لوسارتان"]),
    ("drug_captopril", "captopril", ["کاپتوپریل"]),
    ("drug_metoprolol", "metoprolol", ["متوپرولول"]),
    ("drug_amlodipine", "amlodipine", ["آملودیپین"]),
    ("drug_warfarin", "warfarin", ["وارفارین"]),
    ("drug_metformin", "metformin", ["متفورمین"]),
    ("drug_hydrocortisone", "hydrocortisone", ["هیدروکورتیزون", "هیدروکورتیزن"]),
    ("drug_dexamethasone", "dexamethasone", ["دگزامتازون", "دکسامتازون"]),
    ("drug_ondansetron", "ondansetron", ["اندانسترون", "اوندانسترون"]),
    ("drug_metoclopramide", "metoclopramide", ["متوکلوپرامید", "متوکلوپراماید"]),
    ("drug_acetaminophen", "acetaminophen", ["استامینوفن", "استامینوفین"]),
    ("drug_paracetamol", "paracetamol", ["پاراستامول"]),
    ("drug_midazolam", "midazolam", ["میدازولام"]),
    ("drug_haloperidol", "haloperidol", ["هالوپریدول"]),
    ("drug_atropine", "atropine", ["آتروپین"]),
    ("drug_dobutamine", "dobutamine", ["دوبوتامین"]),
    ("drug_norepinephrine", "norepinephrine", ["نوراپی نفرین", "نور اپی نفرین"]),
    ("drug_salbutamol", "salbutamol", ["سالبوتامول"]),
    ("drug_aminophylline", "aminophylline", ["آمینوفیلین"]),
    ("drug_phenytoin", "phenytoin", ["فنی توئین", "فنی تویین"]),
    ("drug_mannitol", "mannitol", ["مانیتول"]),
    ("drug_propranolol", "propranolol", ["پروپرانولول"]),
]

# Clinical, medical and nursing terms (owner request 2026-12-29, same rules
# as the drugs above): the first form is the usual spelling. When an
# existing rule table already writes that spelling by default (e.g. «سوند» →
# catheter), the entry's output is that rule's target, so every other
# spelling types the same thing; otherwise the output is the usual Persian
# spelling. Only spellings and pronunciations of the same term, never a lay
# synonym, an adjective or an everyday word; a form another entry or rule
# already maps to something else is dropped at build time.
VOCAB_CLINICAL = [
    # signs and symptoms
    ("cl_tachycardia", ["تاکی کاردی"]),
    ("cl_bradycardia", ["برادی کاردی"]),
    ("cl_dyspnea", ["دیس پنه", "دیسپنی"]),
    ("cl_tachypnea", ["تاکی پنه", "تاکی پنی"]),
    ("cl_apnea", ["آپنه"]),
    ("cl_orthopnea", ["ارتوپنه", "ارتوپنی"]),
    ("cl_cyanosis", ["سیانوز", "سیانوزیس"]),
    ("cl_icterus", ["ایکتر"]),
    ("cl_hemoptysis", ["هموپتزی", "هموپتیزی"]),
    ("cl_hematuria", ["هماتوری", "هماچوری", "هماتوریا"]),
    ("cl_melena", ["ملنا"]),
    ("cl_dysuria", ["دیزوری", "دیسوری"]),
    ("cl_oliguria", ["الیگوری", "اولیگوری", "الیگوریا"]),
    ("cl_anuria", ["آنوری", "آنوریا"]),
    ("cl_polyuria", ["پلی اوری", "پلیوری"]),
    ("cl_hypoxia", ["هیپوکسی", "هایپوکسی"]),
    ("cl_hypothermia", ["هیپوترمی", "هایپوترمی"]),
    ("cl_hyperthermia", ["هیپرترمی", "هایپرترمی"]),
    ("cl_hypoglycemia", ["هیپوگلیسمی", "هایپوگلیسمی", "هیپوگلیسیمی"]),
    ("cl_hyperglycemia", ["هیپرگلیسمی", "هایپرگلیسمی", "هیپرگلیسیمی"]),
    ("cl_hypotension", ["هیپوتانسیون", "هایپوتانسیون", "هیپوتنشن", "هایپوتنشن"]),
    ("cl_hypertension_fa", ["هیپرتانسیون", "هایپرتانسیون"]),
    ("cl_hypovolemia", ["هیپوولمی", "هایپوولمی"]),
    ("cl_dehydration", ["دهیدراتاسیون", "دهیدراسیون", "دی هیدراتاسیون"]),
    ("cl_wheezing", ["ویزینگ", "ویزنگ"]),
    ("cl_crackles", ["کراکل", "کرکل"]),
    ("cl_stridor", ["استریدور"]),
    ("cl_murmur", ["سوفل"]),
    ("cl_arrhythmia", ["آریتمی", "اریتمی", "آریتمیا"]),
    ("cl_syncope", ["سنکوپ", "سینکوپ"]),
    ("cl_vertigo", ["ورتیگو"]),
    ("cl_dysphagia", ["دیسفاژی", "دیسفاژیا"]),
    ("cl_ascites", ["آسیت", "آسیتیس"]),
    ("cl_hepatomegaly", ["هپاتومگالی"]),
    ("cl_splenomegaly", ["اسپلنومگالی"]),
    ("cl_lymphadenopathy", ["لنفادنوپاتی"]),
    ("cl_petechiae", ["پتشی"]),
    ("cl_hematoma", ["هماتوم"]),
    ("cl_erythema", ["اریتم", "اریتما"]),
    ("cl_thrombosis", ["ترومبوز", "ترومبوزیس"]),
    ("cl_embolism", ["آمبولی"]),
    ("cl_ischemia", ["ایسکمی"]),
    ("cl_infarction", ["انفارکتوس"]),
    ("cl_pneumonia", ["پنومونی", "پنومونیا"]),
    ("cl_atelectasis", ["آتلکتازی", "آتلکتازیس"]),
    ("cl_pneumothorax", ["پنوموتوراکس", "پنوموتراکس"]),
    ("cl_sepsis", ["سپسیس"]),
    ("cl_cellulitis", ["سلولیت"]),
    ("cl_gangrene", ["گانگرن", "گانگرنه"]),  # «قانقاریا» is a synonym, kept as said
    ("cl_anemia", ["آنمی", "آنمیا"]),
    ("cl_orthostatic", ["ارتوستاتیک", "اورتوستاتیک"]),
    # procedures, devices and nursing care
    ("cl_suction", ["ساکشن"]),
    ("cl_nebulizer", ["نبولایزر", "نبولیزر"]),  # «نبولایز شد» is the verb
    ("cl_intubation", ["اینتوباسیون", "انتوباسیون"]),
    ("cl_extubation", ["اکستوباسیون"]),
    ("cl_ventilator", ["ونتیلاتور", "ونتیلاتر"]),
    ("cl_tracheostomy", ["تراکئوستومی", "تراکیاستومی", "تراکستومی"]),
    ("cl_colostomy", ["کلستومی", "کولوستومی"]),
    ("cl_ileostomy", ["ایلئوستومی", "ایلیوستومی"]),
    ("cl_gastrostomy", ["گاستروستومی"]),
    ("cl_monitoring", ["مانیتورینگ", "مونیتورینگ"]),
    ("cl_cardioversion", ["کاردیوورژن", "کاردیوورسیون"]),
    ("cl_defibrillation", ["دفیبریلاسیون", "دیفیبریلاسیون"]),
    ("cl_defibrillator", ["دفیبریلاتور", "دیفیبریلاتور"]),
    ("cl_transfusion", ["ترانسفوزیون", "ترانسفیوژن"]),
    ("cl_debridement", ["دبریدمان", "دبریدمنت"]),
    ("cl_isolation", ["ایزولاسیون"]),
    ("cl_aspiration", ["آسپیراسیون", "اسپیراسیون"]),
    ("cl_ambu_bag", ["آمبوبگ", "امبوبگ"]),
    ("cl_laryngoscope", ["لارنگوسکوپ"]),
    ("cl_hemodialysis", ["همودیالیز"]),
    ("cl_peritoneal_dialysis", ["دیالیز صفاقی"]),
    ("cl_biopsy", ["بیوپسی"]),
    ("cl_endoscopy", ["آندوسکوپی", "اندوسکوپی"]),
    ("cl_colonoscopy", ["کولونوسکوپی", "کلونوسکوپی"]),
    ("cl_bronchoscopy", ["برونکوسکوپی"]),
    ("cl_echocardiography", ["اکوکاردیوگرافی"]),
    ("cl_angiography", ["آنژیوگرافی", "انژیوگرافی"]),
    ("cl_angioplasty", ["آنژیوپلاستی", "انژیوپلاستی"]),
    ("cl_infusion", ["انفوزیون"]),  # «انفیوژن», «اینفیوژن» read as a negation cue («ن…»): not rewritten
    ("cl_microset", ["میکروست"]),
    ("cl_central_line", ["سانترال"]),  # «سنترال» is also a telephone exchange
    ("cl_shaldon", ["شالدون", "شلدون"]),
    ("cl_chest_tube", ["چست تیوب", "چست تیوپ"]),
    ("cl_hemovac", ["هموواک", "همواک"]),
    ("cl_gavage", ["گاواژ"]),
    ("cl_lavage", ["لاواژ"]),
    ("cl_urinal", ["اورینال", "یورینال"]),
    ("cl_bedpan", ["بدپن", "بدپان"]),
    ("cl_suturing", ["بخیه"]),
    ("cl_catheter", ["سوند"]),
    ("cl_drainage", ["درناژ"]),
    ("cl_pulse_oximeter", ["پالس اکسی متر", "پالس اکسیمتر"]),
]

# Spoken forms that stay as an existing rule decides (or as dictated) but are rare clinical
# spellings the decoder should be biased toward (benchmark misrecognitions such as
# «هموگلوبین» → «همو گلوبین» are exactly this kind of word).
BIAS_EXTRA = {
    "lab_0205": ["هموگلوبین"], "lab_0206": ["هماتوکریت"], "lab_0207": ["پلاکت"], "lab_0217": ["کراتینین"],
    "lab_0219": ["سدیم"], "lab_0220": ["پتاسیم"], "lab_0222": ["کلسیم"], "lab_0223": ["منیزیم"],
    "lab_0236": ["تیروکسین"], "lab_0239": ["تروپونین"], "lab_0212": ["قند خون ناشتا"],
    "diagnosis_0175": ["شکستگی"], "diagnosis_0143": ["نارسایی قلبی"], "diagnosis_0154": ["دیابت"],
    "diagnosis_0145": ["سکته قلبی"], "diagnosis_0146": ["سکته مغزی"],
    "vital_signs_0074": ["اشباع اکسیژن"], "vital_signs_0076": ["نوار قلب"], "vital_signs_0081": ["سونوگرافی"],
    "route_0052": ["زیرجلدی", "زیر پوستی"],
    # v0.3.1: unit and dose-form words («میلی اکی والان», «سوسپانسیون», «شیاف», «ویال») are
    # never biased: a biased unit could replace the unit actually said after a number.
}

# Dictionary concepts the templates also use (their entries get the "templates" source).
TEMPLATE_CONCEPTS = {"vital_signs_0071", "vital_signs_0073", "vital_signs_0074", "lab_0202", "lab_0209", "lab_0210",
                     "route_0049", "vital_signs_0069", "time_frequency_0017"}

# Spelled (letter-name) forms added to dictionary concepts whose output is an acronym.
EXTRA_SPELLED = {"lab_0202", "lab_0209", "lab_0210", "lab_0211", "lab_0212", "vital_signs_0071", "vital_signs_0072",
                 "vital_signs_0082", "vital_signs_0076", "diagnosis_0145", "diagnosis_0146", "diagnosis_0148",
                 "diagnosis_0163", "department_0120", "department_0121", "route_0050", "route_0051", "route_0052",
                 "diet_0083", "time_frequency_0011", "time_frequency_0012", "time_frequency_0013", "lab_0216",
                 "lab_0241", "lab_0242", "lab_0227", "radiology_0249", "radiology_0253", "radiology_0254",
                 "radiology_0256", "diagnosis_0157", "diagnosis_0158", "diagnosis_0159", "diagnosis_0160",
                 "diagnosis_0161", "diagnosis_0142", "diagnosis_0144", "diagnosis_0166", "history_0186",
                 "history_0187", "history_0191", "history_0198", "misc_0117", "misc_0106", "diet_0092",
                 "route_0064", "radiology_0247", "lab_0218", "vital_signs_0070"}
# Letter-name spellings that collide with words or with each other: never generated.
SPELL_BLOCK = {"ای اف", "سی وی دی"}

# Unit words (v0.3.1): the Persian spoken units of src/processing/units.rs (the shared unit
# lexicon the fidelity guard uses) plus the dose-form words the placement table files as units.
# A bias phrase that contains one is refused (here and by Lexicon::validate).
UNIT_WORDS = {canon(x) for x in """
میکرو گرم|میلی گرم|کیلو گرم|گرم|میلی لیتر|سی سی|دسی لیتر|لیتر|میلی اکی والان|میلی مول|واحد بین المللی
|واحد|میلی متر|سانتی متر|کیلو متر|میلی متر جیوه|سانتی متر آب|درصد|درجه|درجه سانتی گراد|درجه سانتیگراد
|درجه فارنهایت|دقیقه|ساعت|روز|هفته|ماه|بار در دقیقه
""".replace("\n", "").split("|") if x.strip()}

# --------------------------------------------------------------------------- build


PLACEMENT_DECODER = "دیکودر"  # «دیکودر (کاندید بایاس، پس از سنجش خطا)»


def contains_unit_word(s: str) -> bool:
    toks = canon(s).split()
    for i in range(len(toks)):
        for j in range(i + 1, len(toks) + 1):
            if " ".join(toks[i:j]) in UNIT_WORDS:
                return True
    return False


def load_owner_dictionary(concepts):
    """Cross-check the 2026-12-21 owner dictionary against the concept table.

    Every row must name a known concept (by English term) and every concept must appear;
    Persian forms are normalized (Arabic ي/ى/ك → Persian) and exact duplicates dropped.
    Returns ({concept id: preferred Persian}, rows kept, duplicates dropped)."""
    by_en = {}
    for cid, c in concepts.items():
        by_en.setdefault(c["en"], []).append(cid)
    seen, kept, dups, preferred, used = set(), 0, 0, {}, set()
    for r in csv.DictReader(OWNER_CSV.open(encoding="utf-8-sig")):
        fa, en = canon(r["فارسی"]), r["English"].strip()
        if (fa, en) in seen:
            dups += 1
            continue
        seen.add((fa, en))
        kept += 1
        ids = by_en.get(en)
        if not ids:
            raise SystemExit(f"owner dictionary row {r['شماره']}: «{en}» is not a known concept")
        target = next((i for i in ids if not D[i]["merge_into"]), ids[0])
        used.update(ids)
        if r["نوع"].strip() == "اصلی":
            preferred.setdefault(target, fa)
    missing = [cid for cid in concepts if cid not in used]
    if missing:
        raise SystemExit(f"concepts missing from the owner dictionary: {missing}")
    return preferred, kept, dups


def load_placement():
    """Persian forms the placement table keeps out of the decoder (text layer, unit, common
    word, negation, ambiguous)."""
    no_bias = set()
    for r in csv.DictReader(PLACEMENT.open(encoding="utf-8-sig")):
        if not r["جای پیشنهادی"].startswith(PLACEMENT_DECODER):
            no_bias.add(canon(r["فارسی"]))
    return no_bias



def load_rules():
    out = {}
    for name in ("corrections.toml", "asr_corrections.toml"):
        for r in tomllib.loads((ROOT / "data" / name).read_text(encoding="utf-8"))["rules"]:
            out[canon(r["from"])] = (r["to"], name, r.get("category", ""))
    return out


def toml_str(s: str) -> str:
    s = s.replace("\\", "\\\\").replace('"', '\\"').replace(ZWNJ, "\\u200C")
    return f'"{s}"'


def toml_list(xs):
    return "[" + ", ".join(toml_str(x) for x in xs) + "]"


def main() -> int:
    rows = list(csv.DictReader(CSV.open(encoding="utf-8-sig")))
    concepts: "OrderedDict[str, dict]" = OrderedDict()
    for r in rows:
        c = concepts.setdefault(r["id"], {"category": r["category"], "en": r["preferred_en"],
                                          "fa": r["preferred_fa"], "variants": []})
        c["variants"].append(r["variant"])
    missing = [cid for cid in concepts if cid not in D]
    extra = [cid for cid in D if cid not in concepts]
    if missing or extra:
        print("decision table out of sync:", missing, extra, file=sys.stderr)
        return 2
    preferred_fa, owner_rows, owner_dups = load_owner_dictionary(concepts)
    for cid, fa in preferred_fa.items():
        concepts[cid]["fa"] = fa
    no_bias = load_placement()
    rules = load_rules()
    template_text = " " + re.sub(r"[^\w]+", " ", canon(TEMPLATES.read_text(encoding="utf-8"))) + " "

    entries = OrderedDict()
    for cid, c in concepts.items():
        d = D[cid]
        target = d["merge_into"] or cid
        e = entries.setdefault(target, {"id": target, "category": concepts[target]["category"],
                                        "output": D[target]["output"], "fa": canon(concepts[target]["fa"]),
                                        "spoken": [], "variants": [], "bias_forms": [], "sources": [],
                                        "note": D[target]["note"]})
        e["sources"].append(cid)
        if cid in TEMPLATE_CONCEPTS:
            e["sources"].append("templates")
    for cid, c in concepts.items():
        d = D[cid]
        e = entries[d["merge_into"] or cid]
        out = e["output"]
        excl = {canon(k) for k in d["exclude"]}
        for v in d["rewrite"] + d["spoken"]:
            if canon(v) in excl and v not in BIAS_EXTRA.get(cid, []):
                raise SystemExit(f"{cid}: {v} both rewritten and excluded")
        # Persian spoken forms that are rewritten
        for v in d["rewrite"] + d["spoken"]:
            cv = canon(v)
            if cv not in e["spoken"]:
                e["spoken"].append(cv)
        if cid in EXTRA_SPELLED and re.fullmatch(r"[A-Z]{2,5}", out):
            s = spell(out)
            if s not in SPELL_BLOCK and s not in e["spoken"]:
                e["spoken"].append(s)
        for v in BIAS_EXTRA.get(cid, []):
            if canon(v) not in e["spoken"]:
                e["spoken"].append(canon(v))
        for v in d["latin"]:
            if canon(v) not in excl and v not in e["variants"] and v != out:
                e["variants"].append(v)

    for tid, inn, spoken in VOCAB_TERMS:
        if tid in entries:
            raise SystemExit(f"{tid}: duplicate vocabulary id")
        e = entries.setdefault(tid, {"id": tid, "category": "medication", "output": canon(spoken[0]),
                                     "fa": canon(spoken[0]), "spoken": [], "variants": [], "bias_forms": [],
                                     "sources": ["vocab_0.3.5"],
                                     "note": f"v0.3.5 vocabulary: {inn}; other spellings are written as the usual one"})
        for s in spoken:
            if canon(s) not in e["spoken"]:
                e["spoken"].append(canon(s))

    taken = {}
    for ent in entries.values():
        for sp in ent["spoken"]:
            taken[sp] = ent["output"]
    for tid, spoken in VOCAB_CLINICAL:
        if tid in entries:
            raise SystemExit(f"{tid}: duplicate vocabulary id")
        usual = canon(spoken[0])
        rule = rules.get(usual)
        out = rule[0] if rule and rule[2] not in ("context_dependent", "unsafe", "dangerous") else usual
        forms = []
        for sp in spoken:
            c = canon(sp)
            other = taken.get(c) or (rules[c][0] if c in rules else None)
            if other is not None and other != out:
                continue  # already maps to something else: dropped
            if c not in forms:
                forms.append(c)
        if not forms:
            continue
        e = entries.setdefault(tid, {"id": tid, "category": "clinical", "output": out, "fa": usual,
                                     "spoken": forms, "variants": [], "bias_forms": [],
                                     "sources": ["vocab_0.3.5"],
                                     "note": "v0.3.5 vocabulary: clinical/nursing term with nurse spellings"})
        for sp in forms:
            taken[sp] = out

    for tid, cat, out, spoken, bias, note in TEMPLATE_TERMS:
        e = entries.setdefault(tid, {"id": tid, "category": cat, "output": out, "fa": "", "spoken": [],
                                     "variants": [], "bias_forms": [], "sources": ["templates"], "note": note})
        for s in spoken:
            if canon(s) not in e["spoken"]:
                e["spoken"].append(canon(s))
        e["template_bias"] = bias

    # flags, bias forms, rewrite decision per spoken form
    for e in entries.values():
        out = e["output"]
        latin_out = bool(re.search(r"[A-Za-z]", out))
        ident = bool(re.fullmatch(r"[A-Za-z]+\d[A-Za-z0-9]*", out)) and not re.fullmatch(r"q\d+h", out)
        e["has_number"] = (has_number(out) and not ident) or any(has_number(s) for s in e["spoken"])
        rewrite_forms, keep_forms = [], []
        bias_only = {canon(x) for cid in e["sources"] for x in BIAS_EXTRA.get(cid, [])}
        for s in e["spoken"]:
            existing = rules.get(s)
            if s in bias_only:
                keep_forms.append(s)  # bias only: stays as dictated / as the existing rule decides
            elif existing is not None:
                keep_forms.append(s)  # an existing rule already decides this form
            elif not latin_out and "vocab_0.3.5" in e["sources"]:
                # v0.3.5 vocabulary: another spelling of the drug → the usual one
                if s == out or has_number(s) or has_negation(s) or everyday(s):
                    keep_forms.append(s)
                else:
                    rewrite_forms.append(s)
            elif not latin_out:
                keep_forms.append(s)  # Persian output: typed as dictated
            elif has_number(s) or has_negation(s) or everyday(s):
                keep_forms.append(s)
            elif f" {s} " in template_text and not is_letter_spelling(s) and e["sources"] != ["templates"]:
                keep_forms.append(s)  # the owner's templates write it in Persian
            else:
                rewrite_forms.append(s)
        e["rewrite_forms"] = rewrite_forms
        # bias: rare clinical spellings only
        bias_forms = []
        for s in e["spoken"]:
            toks = s.split()
            if has_number(s) or has_negation(s) or everyday(s) or len(s.replace(" ", "")) < 4:
                continue
            if s in no_bias or (contains_unit_word(s) and not (is_letter_spelling(s) and s not in UNIT_WORDS)):
                continue  # v0.3.1: placement table / unit words: never biased
            if e.get("template_bias") is False:
                continue
            bias_forms.append(s)
        if "vocab_0.3.5" in e["sources"]:
            # bias the usual spelling only; the other spellings are rewritten, not encouraged
            bias_forms = [b for b in bias_forms if b == e["fa"]]
        e["bias_forms"] = bias_forms
        e["bias"] = bool(bias_forms)
        e["rewrite"] = bool(rewrite_forms or e["variants"])

    lines = [
        "# Sones medical lexicon (generated by scripts/build_medical_lexicon.py — do not edit by hand;",
        "# change the decision tables in the script and regenerate). Review and every decision:",
        "# docs/medical-dictionary-review.md. Sources: data/lexicon/persian_english_medical_dictionary.csv",
        f"# (owner dictionary 2026-12-21, {owner_rows} rows after normalization, {owner_dups} duplicates dropped),",
        "# data/lexicon/medical_dictionary.csv (concept ids, written variants), data/lexicon/placement.csv",
        "# (only decoder-placed forms are biased) and data/lexicon/nursing_templates_fa.txt (owner templates).",
        "#",
        "# Per entry:",
        "#   output     what Sones types for the concept (style guide: English term, BID/TID/QID, ASCII digits;",
        "#              a Persian output means the owner's templates write the word in Persian)",
        "#   fa         the dictionary's preferred Persian term (bilingual gloss reference)",
        "#   spoken     how a nurse says it (normalized Persian, incl. letter-name spellings «سی بی سی»)",
        "#   rewrite    spoken forms the text layer rewrites to `output` (subset of spoken)",
        "#   variants   written/recognized Latin variants normalized to `output` (qd, q.d., b.i.d. ...)",
        "#   bias       spoken forms the decoder is biased toward (rare clinical spellings only)",
        "#   has_number the entry touches a number: never rewritten and never biased",
        "# Spoken forms an existing rule table already maps keep that rule's target.",
        "",
        "schema = 1",
        f'version = "{LEXICON_VERSION}"',
        "",
    ]
    for e in entries.values():
        if e["has_number"]:
            e["bias_forms"], e["rewrite_forms"], e["bias"] = [], [], False
            e["variants"] = [v for v in e["variants"] if has_digit(v) and re.findall(r"\d+", v) == re.findall(r"\d+", e["output"])]
            e["rewrite"] = bool(e["variants"])
        lines.append("[[entry]]")
        lines.append(f"id = {toml_str(e['id'])}")
        lines.append(f"category = {toml_str(e['category'])}")
        lines.append(f"output = {toml_str(e['output'])}")
        if e["fa"]:
            lines.append(f"fa = {toml_str(e['fa'])}")
        lines.append(f"spoken = {toml_list(e['spoken'])}")
        lines.append(f"rewrite = {toml_list(e['rewrite_forms'])}")
        lines.append(f"variants = {toml_list(e['variants'])}")
        lines.append(f"bias = {toml_list(e['bias_forms'])}")
        lines.append(f"has_number = {'true' if e['has_number'] else 'false'}")
        lines.append(f"sources = {toml_list(e['sources'])}")
        if e["note"]:
            lines.append(f"note = {toml_str(e['note'])}")
        lines.append("")
    text = "\n".join(lines)
    if "--exclusions" in sys.argv:
        # exclusions report (docs/medical-dictionary-review.md, appendix): concept, variant, reason
        for cid, d in D.items():
            for k, why in d["exclude"].items():
                print(f"{cid}\t{k}\t{why}")
        return 0
    if "--check" in sys.argv:
        if OUT.read_text(encoding="utf-8") != text:
            print("data/medical_lexicon.toml is stale: run scripts/build_medical_lexicon.py", file=sys.stderr)
            return 1
        return 0
    OUT.write_text(text, encoding="utf-8")
    n = len(entries)
    print(f"{n} entries, {sum(len(e['spoken']) for e in entries.values())} spoken forms, "
          f"{sum(len(e['rewrite_forms']) for e in entries.values())} rewrite forms, "
          f"{sum(len(e['variants']) for e in entries.values())} variants, "
          f"{sum(len(e['bias_forms']) for e in entries.values())} bias phrases")
    return 0


if __name__ == "__main__":
    sys.exit(main())
