//! Clinical review warnings (v0.3.4, first real Windows test).
//!
//! Reads a finished, processed sentence and reports what a nurse should
//! re-check before saving: a vital sign whose value is not physiologically
//! plausible («SpO2 7%»), a temperature whose number was lost («T3
//! سانتی‌گراد»), a garbled blood pressure («بی P-3 روی 85»), an abbreviation
//! that is probably another one («CVC» among lab tests, likely CBC) and,
//! optionally, any negation («ندارد»), because the recognizer can flip
//! «دارد» to «ندارد».
//!
//! This module **never changes text**: it only returns flags, shown as a
//! Persian notice in the bubble and counted in the log (no transcript text
//! is logged). Deterministic, no model.

/// One reason to re-check a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewFlag {
    /// A vital sign with a value outside its plausible range: label, value.
    ImplausibleVital(&'static str, String),
    /// A temperature label whose number was lost (`T3 سانتی‌گراد`).
    TemperatureNumberLost(String),
    /// A blood pressure that is not `systolic/diastolic` in range.
    BloodPressureGarbled,
    /// An abbreviation that is probably another one: (heard, likely).
    SuspiciousTerm(&'static str, &'static str),
    /// A negation word (`ندارد`, `نشد` …).
    Negation(String),
    /// Two numbers side by side with the second one 30 (`1200 30`): the
    /// recognizer often hears the unit «سی‌سی» (cc) as 30. Value of the first.
    CcHeardAsThirty(String),
}

impl ReviewFlag {
    /// Short stable name for the log (no transcript text).
    pub fn kind(&self) -> &'static str {
        match self {
            ReviewFlag::ImplausibleVital(..) => "implausible_vital",
            ReviewFlag::TemperatureNumberLost(_) => "temperature_number_lost",
            ReviewFlag::BloodPressureGarbled => "blood_pressure_garbled",
            ReviewFlag::SuspiciousTerm(..) => "suspicious_term",
            ReviewFlag::Negation(_) => "negation",
            ReviewFlag::CcHeardAsThirty(_) => "cc_heard_as_thirty",
        }
    }
}

/// Word without surrounding punctuation (ZWNJ kept inside).
fn core(word: &str) -> &str {
    word.trim_matches(|c: char| {
        !(c.is_alphanumeric() || c == '%' || c == '/' || c == '.' || c == '-' || c == '\u{200c}')
    })
    .trim_end_matches('.')
}

/// Leading number of a token (`97%`, `88/min`, `36.7`, `36.7°C`).
fn number(token: &str) -> Option<f64> {
    let digits: String = token
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if digits.is_empty() || !digits.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    digits.trim_end_matches('.').parse().ok()
}

fn fmt(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

const NEGATION_EXACT: &[&str] = &[
    "نشد",
    "نیست",
    "نمی\u{200c}باشد",
    "نمیباشد",
    "نمی\u{200c}شود",
];

fn is_negation(word: &str) -> bool {
    word.starts_with("ندار") || word.starts_with("نداشت") || NEGATION_EXACT.contains(&word)
}

fn is_temperature_unit(word: &str) -> bool {
    let w = word.replace('\u{200c}', "");
    w == "درجه" || w.starts_with("سانتیگراد") || w.starts_with("°c") || w == "سانتی"
}

/// Flags for one processed sentence. `negations`: also flag negation words.
pub fn review_flags(text: &str, negations: bool) -> Vec<ReviewFlag> {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| core(w).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let mut flags = Vec::new();
    let push = |f: ReviewFlag, flags: &mut Vec<ReviewFlag>| {
        if !flags.contains(&f) {
            flags.push(f);
        }
    };
    for (i, w) in lower.iter().enumerate() {
        let next = lower.get(i + 1).map(String::as_str).unwrap_or("");
        let after = lower.get(i + 2).map(String::as_str).unwrap_or("");
        let ranged = |label: &'static str, lo: f64, hi: f64, flags: &mut Vec<ReviewFlag>| {
            if let Some(v) = number(next)
                && !(lo..=hi).contains(&v)
            {
                push(ReviewFlag::ImplausibleVital(label, fmt(v)), flags);
            }
        };
        match w.as_str() {
            "spo2" => ranged("SpO2", 50.0, 100.0, &mut flags),
            "t" | "temp" => ranged("T", 30.0, 45.0, &mut flags),
            "pr" | "hr" => ranged("PR", 20.0, 250.0, &mut flags),
            "rr" => ranged("RR", 4.0, 60.0, &mut flags),
            "bp" if next.starts_with(|c: char| c.is_ascii_digit()) => {
                let ok = next
                    .split_once('/')
                    .is_some_and(|(s, d)| match (number(s), number(d)) {
                        (Some(s), Some(d)) => {
                            (50.0..=260.0).contains(&s) && (20.0..=160.0).contains(&d) && s > d
                        }
                        _ => false,
                    });
                if !ok {
                    push(ReviewFlag::BloodPressureGarbled, &mut flags);
                }
            }
            _ => {}
        }
        // «T3 سانتی‌گراد», «T3 درجه»: the temperature number was lost.
        if w.len() > 1
            && w.starts_with('t')
            && w[1..].chars().all(|c| c.is_ascii_digit())
            && (is_temperature_unit(next) || is_temperature_unit(after))
        {
            push(
                ReviewFlag::TemperatureNumberLost(words[i].clone()),
                &mut flags,
            );
        }
        // «P-3 روی 85»: letters glued to a digit before a «روی» ratio.
        if next == "روی"
            && w.contains('-')
            && w.chars().any(|c| c.is_ascii_alphabetic())
            && w.chars().any(|c| c.is_ascii_digit())
        {
            push(ReviewFlag::BloodPressureGarbled, &mut flags);
        }
        if w == "cvc" && lower.iter().any(|x| x.starts_with("آزمایش")) {
            push(ReviewFlag::SuspiciousTerm("CVC", "CBC"), &mut flags);
        }
        // «سرم 1200 30 در 24 ساعت»: «سی‌سی» heard as 30.
        if next == "30" && !w.is_empty() && w.chars().all(|c| c.is_ascii_digit()) {
            push(ReviewFlag::CcHeardAsThirty(words[i].clone()), &mut flags);
        }
        if negations && is_negation(&words[i]) {
            push(ReviewFlag::Negation(words[i].clone()), &mut flags);
        }
    }
    flags
}

/// Persian notice for the bubble, or `None` when nothing needs a review.
pub fn notice_fa(flags: &[ReviewFlag]) -> Option<String> {
    if flags.is_empty() {
        return None;
    }
    let parts: Vec<String> = flags
        .iter()
        .map(|f| match f {
            ReviewFlag::ImplausibleVital(label, v) => format!("مقدار {label} = {v} غیرعادی است"),
            ReviewFlag::TemperatureNumberLost(t) => format!("عدد دما ثبت نشد («{t}»)"),
            ReviewFlag::BloodPressureGarbled => "فشار خون ناقص یا نامعتبر است".to_string(),
            ReviewFlag::SuspiciousTerm(heard, likely) => {
                format!("«{heard}» در آزمایش‌ها؛ شاید {likely} بوده")
            }
            ReviewFlag::Negation(w) => format!("جمله نفی دارد («{w}»)"),
            ReviewFlag::CcHeardAsThirty(v) => {
                format!("«{v} 30»؛ شاید «{v} سی‌سی» بوده")
            }
        })
        .collect();
    Some(format!(
        "بازبینی کنید: {}. متن تغییری نکرده است.",
        parts.join("؛ ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str, neg: bool) -> Vec<&'static str> {
        review_flags(text, neg)
            .iter()
            .map(ReviewFlag::kind)
            .collect()
    }

    #[test]
    fn flags_the_vital_sign_errors_of_the_first_real_test() {
        let text = "V/S اولیه شامل PR 88/min T3 سانتی\u{200c}گراد SpO2 7% و BP 140/85 mmHg می\u{200c}باشد.";
        let flags = review_flags(text, false);
        assert!(flags.contains(&ReviewFlag::ImplausibleVital("SpO2", "7".into())));
        assert!(flags.contains(&ReviewFlag::TemperatureNumberLost("T3".into())));
        assert_eq!(flags.len(), 2, "{flags:?}");
        assert_eq!(
            kinds("بی P-3 روی 85 mmHg SBO2 97 درصد، T3 درجه", false),
            ["blood_pressure_garbled", "temperature_number_lost"]
        );
        assert_eq!(
            kinds("نتیجه آزمایش‌های PT CVC و BG ضمیمه شد", false),
            ["suspicious_term"]
        );
    }

    #[test]
    fn plausible_vitals_and_plain_sentences_are_not_flagged() {
        for text in [
            "PR 88/min، T 36.7 درجه، SpO2 97%، BP 140/85 mmHg، RR 16/min",
            "BP 130/80 و SpO2 98 درصد و تمپ 36.8 درجه سانتی\u{200c}گراد",
            "CVC گذاشته شد و پانسمان تمیز است",
            "بیمار OOB با کمک راه می\u{200c}رود.",
        ] {
            assert!(
                review_flags(text, true).is_empty(),
                "{text}: {:?}",
                review_flags(text, true)
            );
        }
    }

    #[test]
    fn out_of_range_values_are_flagged() {
        assert_eq!(kinds("T 50 درجه", false), ["implausible_vital"]);
        assert_eq!(kinds("PR 8/min", false), ["implausible_vital"]);
        assert_eq!(kinds("RR 99/min", false), ["implausible_vital"]);
        assert_eq!(kinds("BP 85/140", false), ["blood_pressure_garbled"]);
        assert_eq!(kinds("SpO2 970%", false), ["implausible_vital"]);
    }

    #[test]
    fn cc_heard_as_thirty_is_flagged() {
        assert_eq!(
            review_flags("سرم 1200 30 در 24 ساعت دریافت کرد.", false),
            vec![ReviewFlag::CcHeardAsThirty("1200".into())]
        );
        assert_eq!(
            kinds("برون‌ده ادراری 450 30 است", false),
            ["cc_heard_as_thirty"]
        );
        assert!(review_flags("ساعت 10 و 30 دقیقه، 30 سی‌سی", false).is_empty());
        let msg = notice_fa(&review_flags("450 30", false)).unwrap();
        assert!(msg.contains("450 سی‌سی"), "{msg}");
    }

    #[test]
    fn negations_are_flagged_only_when_asked() {
        let text = "فشار خون ندارد، بیماری کبدی ندارد و عارضه دارویی مشاهده نشد.";
        assert!(review_flags(text, false).is_empty());
        assert_eq!(
            review_flags(text, true),
            vec![
                ReviewFlag::Negation("ندارد".into()),
                ReviewFlag::Negation("نشد".into())
            ]
        );
        let msg = notice_fa(&review_flags(text, true)).unwrap();
        assert!(
            msg.contains("ندارد") && msg.contains("متن تغییری نکرده"),
            "{msg}"
        );
        assert_eq!(notice_fa(&[]), None);
    }
}
