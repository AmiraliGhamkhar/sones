//! Regression cases from the first real Windows session (2026-12-24, Word,
//! one speaker reading the admission / handover / discharge script). Each
//! input is a recognizer spelling seen in that session; the output is what
//! the nurse dictated. Numbers and negations are never touched.

use sones::processing::{NormalizeOptions, Pipeline, TermStyle};

fn run(input: &str) -> String {
    Pipeline::new(NormalizeOptions::default(), false)
        .unwrap()
        .with_term_style(TermStyle::Replace)
        .process(input)
        .text
}

#[test]
fn recognizer_spellings_from_test1_are_restored() {
    let cases = [
        ("با تشخیص آن ژن ناپایدار", "با تشخیص آنژین ناپایدار"),
        ("آنجاکت صورتی رنگ", "آنژیوکت صورتی رنگ"),
        ("به روش آیسبار تحویل", "به روش ISBAR تحویل"),
        ("با روش آیس\u{200c}بار", "با روش ISBAR"),
        ("اسپیوتون 96 درصد", "SpO2 96%"),
        ("سپیوتو 98 درصد", "SpO2 98%"),
        ("ایسکمی میوکارت", "ایسکمی میوکارد"),
        (
            "ترور پوستی مناسب و مخاطب دهان مرطوب",
            "تورگور پوستی مناسب و مخاط دهان مرطوب",
        ),
        ("بررسی نوروبسکولار اندام", "بررسی نوروواسکولار اندام"),
        ("مردم اکها نرمال است", "مردمک\u{200c}ها نرمال است"),
        (
            "بیمار او بی با کمک راه می\u{200c}رود",
            "بیمار OOB با کمک راه می\u{200c}رود",
        ),
        ("فلپیت و قرمزی ندارد", "فلبیت و قرمزی ندارد"),
        ("سروم در جریان قرار گرفت", "سرم در جریان قرار گرفت"),
        ("حارظه دارویی مشاهده نشد", "عارضه دارویی مشاهده نشد"),
        ("پرسشی مویرگی 2 ثانیه", "پرشدگی مویرگی 2 ثانیه"),
        ("نوبت ویز بعدی اخذ شد", "نوبت ویزیت بعدی اخذ شد"),
        ("سابقه جراحی آپندکتومی", "سابقه جراحی آپاندکتومی"),
        (
            "نرس کال قرار داده شد، بتساید آپ.",
            "نرس کال قرار داده شد، Bed Side Up.",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(run(input), expected, "input: {input}");
    }
}

#[test]
fn catheter_gauge_is_written_as_g_only_after_size() {
    assert_eq!(
        run("آن ژوکت سایز 20 جی در دست چپ"),
        "آنژیوکت سایز 20G در دست چپ"
    );
    assert_eq!(
        run("IV لاینز سایز 20 جی به رنگ صورتی"),
        "IV-Line سایز 20G به رنگ صورتی"
    );
    assert_eq!(
        run("IV لاین سایز 18 چی از دست چپ"),
        "IV-Line سایز 18G از دست چپ"
    );
    // Outside 14–26, or without «سایز», nothing changes.
    assert_eq!(run("سایز 30 جی"), "سایز 30 جی");
    assert_eq!(
        run("IV-Line سایز 20 می\u{200c}باشد"),
        "IV-Line سایز 20 می\u{200c}باشد"
    );
}

#[test]
fn negations_and_numbers_survive_the_new_corrections() {
    assert_eq!(run("هیروید ندارد"), "thyroid ندارد");
    assert!(run("فشار خون دارد").contains("دارد"));
    assert!(run("فلپیت ندارد").ends_with("ندارد"));
    assert!(run("سپیوتو 97 درصد").contains("97"));
}
