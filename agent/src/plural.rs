//! CLDR's cardinal plural categories (CLDR 46) for whole numbers, for the
//! catalogs' languages: the helper's counts are never fractions, so only
//! each rule's integer part is here. A test checks every language against
//! JavaScript's Intl.PluralRules, as the window uses it.

/// The category of `n` in `tag`'s language: "zero", "one", "two", "few",
/// "many" or "other"
pub fn category(tag: &str, n: u64) -> &'static str {
    let lang = tag.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    let (n10, n100) = (n % 10, n % 100);
    // the Romance languages' "many": a whole million, two million…
    let million = n != 0 && n.is_multiple_of(1_000_000);
    match lang.as_str() {
        "ja" | "ko" | "zh" | "th" | "vi" => "other",
        "fr" => match n {
            0 | 1 => "one",
            _ if million => "many",
            _ => "other",
        },
        "pt" if tag.eq_ignore_ascii_case("pt-PT") => match n {
            1 => "one",
            _ if million => "many",
            _ => "other",
        },
        "pt" => match n {
            0 | 1 => "one",
            _ if million => "many",
            _ => "other",
        },
        "es" | "it" | "ca" => match n {
            1 => "one",
            _ if million => "many",
            _ => "other",
        },
        "hi" => match n {
            0 | 1 => "one",
            _ => "other",
        },
        "is" => {
            if n10 == 1 && n100 != 11 {
                "one"
            } else {
                "other"
            }
        }
        "he" => match n {
            1 => "one",
            2 => "two",
            _ => "other",
        },
        "ar" => match n {
            0 => "zero",
            1 => "one",
            2 => "two",
            _ if (3..=10).contains(&n100) => "few",
            _ if (11..=99).contains(&n100) => "many",
            _ => "other",
        },
        "ru" | "uk" => {
            if n10 == 1 && n100 != 11 {
                "one"
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                "few"
            } else {
                "many"
            }
        }
        "pl" => {
            if n == 1 {
                "one"
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                "few"
            } else {
                "many"
            }
        }
        "cs" | "sk" => match n {
            1 => "one",
            2..=4 => "few",
            _ => "other",
        },
        "hr" | "sr" => {
            if n10 == 1 && n100 != 11 {
                "one"
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                "few"
            } else {
                "other"
            }
        }
        "sl" => match n100 {
            1 => "one",
            2 => "two",
            3 | 4 => "few",
            _ => "other",
        },
        "lt" => {
            if n10 == 1 && !(11..=19).contains(&n100) {
                "one"
            } else if n10 >= 2 && !(11..=19).contains(&n100) {
                "few"
            } else {
                "other"
            }
        }
        "lv" => {
            if n10 == 0 || (11..=19).contains(&n100) {
                "zero"
            } else if n10 == 1 && n100 != 11 {
                "one"
            } else {
                "other"
            }
        }
        "ro" | "mo" => {
            if n == 1 {
                "one"
            } else if n == 0 || (1..=19).contains(&n100) {
                "few"
            } else {
                "other"
            }
        }
        "tl" | "fil" => {
            if matches!(n10, 4 | 6 | 9) {
                "other"
            } else {
                "one"
            }
        }
        // English, German, the Nordic languages, Dutch, Estonian, Basque,
        // Greek, Bulgarian, Hungarian, Turkish, Galician, Esperanto…
        _ => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_known_categories() {
        let cases = [
            ("en-GB", 1, "one"),
            ("en-GB", 0, "other"),
            ("ru", 21, "one"),
            ("ru", 11, "many"),
            ("ru", 22, "few"),
            ("ru", 112, "many"),
            ("pl", 22, "few"),
            ("pl", 21, "many"),
            ("ar", 0, "zero"),
            ("ar", 103, "few"),
            ("ar", 111, "many"),
            ("ar", 100, "other"),
            ("fr", 0, "one"),
            ("fr", 1_000_000, "many"),
            ("pt-PT", 0, "other"),
            ("pt-BR", 0, "one"),
            ("sl", 102, "two"),
            ("lv", 10, "zero"),
            ("lt", 12, "other"),
            ("ro", 101, "few"),
            ("tl", 4, "other"),
            ("tl", 14, "other"),
            ("tl", 11, "one"),
            ("he", 2, "two"),
            ("he", 20, "other"),
            ("ja", 1, "other"),
        ];
        for (tag, n, want) in cases {
            assert_eq!(category(tag, n), want, "{tag} {n}");
        }
    }
}
