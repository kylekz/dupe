//! Copy marks in file names: Explorer's ` (1)` and ` - Copy`, and other systems' equivalents.

use std::collections::HashSet;

/// The word for a copy that Explorer and others write, in the languages Windows
/// is commonly shown in. In lower case.
const COPY_WORDS: [&str; 32] = [
    "copy",
    "kopie",     // German, Dutch, Czech
    "copie",     // French, Romanian
    "copiere",   // Romanian
    "copia",     // Spanish, Italian, Portuguese, Galician
    "cópia",     // Portuguese
    "còpia",     // Catalan
    "kopi",      // Danish, Norwegian
    "kopia",     // Swedish, Polish, Basque
    "kópia",     // Slovak
    "kopio",     // Finnish
    "kopya",     // Turkish
    "kopija",    // Croatian, Slovenian, Serbian, Lithuanian, Latvian
    "koopia",    // Estonian
    "másolat",   // Hungarian
    "αντίγραφο", // Greek
    "копия",     // Russian
    "копія",     // Ukrainian
    "копие",     // Bulgarian
    "копија",    // Serbian
    "コピー",    // Japanese
    "복사본",    // Korean
    "副本",      // Simplified Chinese
    "複製",      // Traditional Chinese
    "複本",      // Traditional Chinese
    "نسخة",      // Arabic
    "עותק",      // Hebrew
    "สำเนา",     // Thai
    "sao chép",  // Vietnamese
    "bản sao",   // Vietnamese
    "salin",     // Indonesian
    "salinan",   // Malay
];

/// What stands between the word and the name in `Copy of x`, in those languages.
const LINKS: [&str; 8] = ["of", "von", "van", "de", "di", "da", "av", "af"];

/// `name` (a file name with its extension) without its copy mark, or `None`
/// when it has none.
///
/// Some marks are plain numbers a camera could have written (`IMG_1`,
/// `holiday 2`): those count only when `siblings`, the other names in the
/// group, hold the name without the mark, with any extension.
///
/// Stacked marks all go: `a - Copy (2) (1).jpg` is `a.jpg`. The extension stays
/// as written, and the plain name is never empty nor one Windows keeps for devices
/// (`CON.jpg`). A number of four digits or with a leading zero is no mark:
/// `Movie (2019).mp4`, `scan (01).jpg`.
pub fn without_copy_mark(name: &str, siblings: &[&str]) -> Option<String> {
    unmarked(name, &Stems::of(siblings)).pop()
}

/// Names without their extensions, to look up without case.
pub(crate) struct Stems(HashSet<String>);

impl Stems {
    pub(crate) fn of(names: &[impl AsRef<str>]) -> Self {
        Self(
            names
                .iter()
                .map(|name| folded(split(name.as_ref()).0))
                .collect(),
        )
    }

    fn hold(&self, stem: &str) -> bool {
        self.0.contains(&folded(stem))
    }
}

/// The names that taking off one mark at a time gives, the plain name last.
/// Empty when `name` has no mark. `siblings` may hold `name` itself.
pub(crate) fn unmarked(name: &str, siblings: &Stems) -> Vec<String> {
    let (mut stem, extension) = split(name);
    let mut names = Vec::new();
    while let Some(plain) = without_last_mark(stem, siblings) {
        names.push(format!("{plain}{extension}"));
        stem = plain;
    }
    names
}

/// The names just before and after `name` when it ends in a bare ` (12)`.
///
/// Explorer numbers the files of a batch rename the way it numbers copies, so
/// `Holiday (12).jpg` with a `Holiday (11).jpg` beside it may be the twelfth photo
/// of a holiday and no copy at all.
pub(crate) fn series_neighbours(name: &str) -> Vec<String> {
    let (stem, extension) = split(name);
    let Some((head, number)) = in_brackets(stem, '(', ')') else {
        return Vec::new();
    };
    let copies = marks_with_word(head.trim_end()).any(|mark| mark.sure);
    let Some(number) = count(number).filter(|_| head.ends_with(char::is_whitespace) && !copies)
    else {
        return Vec::new();
    };
    [number - 1, number + 1]
        .into_iter()
        .filter(|&n| n > 0)
        .map(|n| format!("{head}({n}){extension}"))
        .collect()
}

/// `text` as names are compared: without case, as Windows does.
pub(crate) fn folded(text: &str) -> String {
    fold(text).collect()
}

/// Whether two names are the same without case.
pub(crate) fn same(a: &str, b: &str) -> bool {
    fold(a).eq(fold(b))
}

fn fold(text: &str) -> impl Iterator<Item = char> {
    text.chars().flat_map(char::to_lowercase)
}

/// The stem, and the extension with its dot.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// A mark that could be taken off a stem.
struct Mark<'a> {
    plain: &'a str,
    /// Nothing but a copy is named so. Otherwise a sibling must have the plain name.
    sure: bool,
}

fn without_last_mark<'a>(stem: &'a str, siblings: &Stems) -> Option<&'a str> {
    let stem = stem.trim_end();
    let number = marks_with_number(stem);
    marks_with_word(stem)
        // `x - Copy (2)` is one mark, so the word is looked for behind the number first.
        .chain(number.iter().flat_map(|mark| marks_with_word(mark.plain)))
        .chain(marks_in_front(stem))
        .chain(copy_in_brackets(stem))
        .find(|mark| is_usable(mark, siblings))
        .or_else(|| number.into_iter().find(|mark| is_usable(mark, siblings)))
        .map(|mark| mark.plain)
}

fn is_usable(mark: &Mark, siblings: &Stems) -> bool {
    !mark.plain.trim().is_empty()
        && !is_reserved(mark.plain)
        && (mark.sure || siblings.hold(mark.plain))
}

/// `x (2)` for sure, and maybe `x(2)`, `x[2]`, `x_2`, `x-2`, `x~2`, `x 2`.
fn marks_with_number(stem: &str) -> Option<Mark<'_>> {
    if let Some((head, _)) = in_brackets(stem, '(', ')').filter(|(_, n)| count(n).is_some()) {
        return Some(Mark {
            plain: head.trim_end(),
            sure: head.ends_with(char::is_whitespace),
        });
    }
    if let Some((head, _)) = in_brackets(stem, '[', ']').filter(|(_, n)| count(n).is_some()) {
        return Some(Mark {
            plain: head.trim_end(),
            sure: false,
        });
    }
    let (head, number) = stem.rsplit_once(['_', '-', '~', ' '])?;
    count(number)?;
    Some(Mark {
        plain: head.trim_end(),
        sure: false,
    })
}

/// `x - Copy` in any language and `x copy` for sure, and maybe `x kopie`, `x_copy`, `x-copy`.
fn marks_with_word(stem: &str) -> impl Iterator<Item = Mark<'_>> {
    const DASHES: [char; 3] = ['-', '–', '—'];
    COPY_WORDS.iter().filter_map(move |word| {
        let head = strip_word_at_end(stem, word)?;
        let spaced = head.ends_with(char::is_whitespace);
        let head = head.trim_end();
        if let Some(before) = head.strip_suffix(DASHES) {
            Some(Mark {
                plain: before.trim_end(),
                sure: spaced && before.ends_with(char::is_whitespace),
            })
        } else if spaced {
            Some(Mark {
                plain: head,
                sure: *word == "copy",
            })
        } else {
            head.strip_suffix('_')
                .map(|plain| Mark { plain, sure: false })
        }
    })
}

/// `Copy of x` and Windows XP's `Copy (2) of x` for sure, and maybe the same in other
/// languages: `Copia de seguridad` is Spanish for a backup.
fn marks_in_front(stem: &str) -> impl Iterator<Item = Mark<'_>> {
    COPY_WORDS.iter().filter_map(move |word| {
        let rest = strip_word_at_start(stem, word)?;
        let mut rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
        if let Some((number, after)) = rest.strip_prefix('(').and_then(|r| r.split_once(") "))
            && count(number).is_some()
        {
            rest = after.trim_start();
        }
        Some(match rest.split_once(' ') {
            Some((link, plain)) if LINKS.iter().any(|known| same(known, link)) => Mark {
                plain: plain.trim_start(),
                sure: *word == "copy" && same(link, "of"),
            },
            _ => Mark {
                plain: rest,
                sure: false,
            },
        })
    })
}

/// What Linux file managers write: `x (copy)`, `x (Copy 2)`, `x (another copy)`, `x (3rd copy)`.
fn copy_in_brackets(stem: &str) -> Option<Mark<'_>> {
    let (head, inside) = in_brackets(stem, '(', ')')?;
    let is_word = |text: &str| COPY_WORDS.iter().any(|word| same(word, text));
    let is_mark = is_word(inside)
        || inside
            .rsplit_once(' ')
            .is_some_and(|(word, number)| is_word(word) && count(number).is_some())
        || inside.split_once(' ').is_some_and(|(which, word)| {
            same(word, "copy") && (same(which, "another") || is_ordinal(which))
        });
    (is_mark && head.ends_with(char::is_whitespace)).then(|| Mark {
        plain: head.trim_end(),
        sure: true,
    })
}

/// `x (inside)` as `x ` and `inside`.
fn in_brackets(stem: &str, open: char, close: char) -> Option<(&str, &str)> {
    stem.strip_suffix(close)?.rsplit_once(open)
}

/// The number of a copy. Nothing numbers copies as `007`, and `2019` is a year.
fn count(text: &str) -> Option<u32> {
    let plain = (1..=3).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_digit())
        && !text.starts_with('0');
    plain.then(|| text.parse().ok()).flatten()
}

/// `3rd`, `21st`.
fn is_ordinal(text: &str) -> bool {
    ["st", "nd", "rd", "th"]
        .iter()
        .any(|end| strip_word_at_end(text, end).is_some_and(|number| count(number).is_some()))
}

/// `word` is in lower case.
fn strip_word_at_end<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let mut rest = text.chars();
    for expected in word.chars().rev() {
        if !rest.next_back()?.to_lowercase().eq([expected]) {
            return None;
        }
    }
    Some(rest.as_str())
}

/// `word` is in lower case.
fn strip_word_at_start<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let mut rest = text.chars();
    for expected in word.chars() {
        if !rest.next()?.to_lowercase().eq([expected]) {
            return None;
        }
    }
    Some(rest.as_str())
}

/// Names Windows keeps for devices, whatever follows the first dot.
fn is_reserved(stem: &str) -> bool {
    let base = folded(stem.split('.').next().unwrap_or_default().trim_end());
    let port = base
        .strip_prefix("com")
        .or_else(|| base.strip_prefix("lpt"))
        .is_some_and(|port| {
            let mut port = port.chars();
            port.next()
                .is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
                && port.next().is_none()
        });
    port || ["con", "prn", "aux", "nul"].contains(&base.as_str())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn alone(name: &str) -> Option<String> {
        without_copy_mark(name, &[])
    }

    #[track_caller]
    fn becomes(name: &str, plain: &str) {
        assert_eq!(alone(name).as_deref(), Some(plain), "{name}");
    }

    #[track_caller]
    fn stays(name: &str, siblings: &[&str]) {
        assert_eq!(without_copy_mark(name, siblings), None, "{name}");
    }

    #[test]
    fn explorer_marks() {
        becomes("tokyo-night (1).jpg", "tokyo-night.jpg");
        becomes("IMG_4410 (1).HEIC", "IMG_4410.HEIC");
        becomes("clip_0031 (27).mov", "clip_0031.mov");
        becomes("IMG_4410 - Copy.jpg", "IMG_4410.jpg");
        becomes("IMG_4410 - Copy (2).jpg", "IMG_4410.jpg");
        becomes("IMG_4410 - COPY.JPG", "IMG_4410.JPG");
        // Windows XP.
        becomes("Copy (2) of IMG_4410.jpg", "IMG_4410.jpg");
    }

    #[test]
    fn explorer_marks_in_other_languages() {
        for mark in [
            " - Kopie",
            " - Kopie (2)",
            " – kopie",
            " - Copie",
            " - copia",
            " - Copia (3)",
            " - Cópia",
            " - CÓPIA",
            " - Kopi",
            " — kopia",
            " - Kopio",
            " - Kopya",
            " - Másolat",
            " - Αντίγραφο",
            " — копия",
            " - Копия (2)",
            " — копія",
            " - コピー",
            " - コピー (2)",
            " - 복사본",
            " - 副本",
            " - 副本 (2)",
            " - 複製",
            " - نسخة",
            " - עותק",
            " - Sao chép",
        ] {
            becomes(&format!("Urlaub{mark}.jpg"), "Urlaub.jpg");
        }
    }

    #[test]
    fn stacked_marks_all_go() {
        becomes("a - Copy (2) (1).jpg", "a.jpg");
        becomes("a - Copy - Copy.jpg", "a.jpg");
        becomes("a (1) (1) - Kopie.jpg", "a.jpg");
        becomes("Copy of Copy of a (3).jpg", "a.jpg");
        assert_eq!(
            unmarked("a - Copy (2) (1).jpg", &Stems::of(&[""])),
            ["a - Copy (2).jpg", "a.jpg"]
        );
    }

    #[test]
    fn marks_of_other_systems() {
        for name in [
            "beach (copy).jpg",
            "beach (another copy).jpg",
            "beach (3rd copy).jpg",
            "beach (21st copy).jpg",
            "beach (Copy).jpg",
            "beach (Copy 2).jpg",
            "beach copy.jpg",
            "beach copy 2.jpg",
            "Copy of beach.jpg",
        ] {
            becomes(name, "beach.jpg");
        }
    }

    #[test]
    fn plain_numbers_need_a_sibling_with_the_plain_name() {
        for name in [
            "beach_1.jpg",
            "beach-1.jpg",
            "beach~2.jpg",
            "beach 2.jpg",
            "beach(1).jpg",
            "beach[1].jpg",
            "beach_copy.jpg",
            "beach-copy.jpg",
            "beach kopie.jpg",
            "Kopie von beach.jpg",
            "Копия beach.jpg",
        ] {
            stays(name, &[]);
            stays(name, &["beach_2.jpg", "beaches.jpg", "beach (1).jpg"]);
            for sibling in ["beach.jpg", "BEACH.JPG", "Beach.heic"] {
                assert_eq!(
                    without_copy_mark(name, &["other.jpg", sibling]).as_deref(),
                    Some("beach.jpg"),
                    "{name} beside {sibling}"
                );
            }
        }
        // Another scheme on top of a plain number.
        assert_eq!(
            without_copy_mark("VID_20240817_1 (1).mp4", &["VID_20240817.mp4"]).as_deref(),
            Some("VID_20240817.mp4")
        );
        becomes("VID_20240817_1 (1).mp4", "VID_20240817_1.mp4");
    }

    #[test]
    fn names_that_only_look_marked_stay() {
        for name in [
            "Movie (2019).mp4",
            "IMG_1.jpg",
            "IMG_4410.jpg",
            "scan (1 of 3).jpg",
            "scan (01).jpg",
            "photo (0).jpg",
            "wall (800x600).png",
            "Beach (sunset).jpg",
            "floor-copy.jpg",
            "photocopy.jpg",
            "Copyright.jpg",
            "Copy of.jpg",
            "Copia de seguridad.jpg",
            "2024-08-17.jpg",
        ] {
            stays(name, &[]);
        }
        stays("Movie (2019).mp4", &["Movie.mp4"]);
        becomes("Movie (2019) (1).mp4", "Movie (2019).mp4");
    }

    #[test]
    fn a_mark_with_no_name_in_front_stays() {
        for name in [
            "(1).jpg",
            " (1).jpg",
            "_1.jpg",
            " - Copy.jpg",
            "- Copy.jpg",
            "copy.jpg",
            " copy.jpg",
            "(copy).jpg",
            ".jpg",
            "",
        ] {
            stays(name, &["", ".jpg"]);
        }
        becomes("(1) (2).jpg", "(1).jpg");
        becomes("- Copy (2).jpg", "- Copy.jpg");
    }

    #[test]
    fn never_a_name_windows_keeps_for_devices() {
        stays("CON (1).jpg", &[]);
        stays("lpt1 - Copy.jpg", &[]);
        stays("aux.old (1).jpg", &[]);
        becomes("Conference (1).jpg", "Conference.jpg");
        becomes("com10 (1).jpg", "com10.jpg");
    }

    #[test]
    fn neighbours_in_a_series() {
        assert_eq!(
            series_neighbours("Holiday (12).jpg"),
            ["Holiday (11).jpg", "Holiday (13).jpg"]
        );
        assert_eq!(series_neighbours("Holiday (1).jpg"), ["Holiday (2).jpg"]);
        for name in [
            "Holiday.jpg",
            "Holiday - Copy (2).jpg",
            "Holiday (2019).jpg",
        ] {
            assert!(series_neighbours(name).is_empty(), "{name}");
        }
    }

    const SURE_MARKS: [&str; 9] = [
        " (1)",
        " (12)",
        " - Copy",
        " - Copy (2)",
        " - Kopie",
        " — копия",
        " (copy)",
        " (3rd copy)",
        " copy 2",
    ];

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(1500) })]

        #[test]
        fn any_stack_of_marks_comes_off(
            base in "[A-Za-zÀ-ÿ][A-Za-zÀ-ÿ_]{0,8}[A-Za-zÀ-ÿ]",
            marks in prop::collection::vec(prop::sample::select(SURE_MARKS.to_vec()), 1..5),
            extension in prop::sample::select(vec!["jpg", "JPG", "Heic", "mp4"]),
        ) {
            prop_assume!(!COPY_WORDS.contains(&folded(&base).as_str()) && !is_reserved(&base));
            let name = format!("{base}{}.{extension}", marks.concat());
            prop_assert_eq!(alone(&name), Some(format!("{base}.{extension}")));
        }

        #[test]
        fn whatever_the_name_the_result_is_a_plain_and_usable_one(
            name in r"(\PC|[ ()\[\]_~.\-12]|copy|Copy of | - Copy|コピー|İ|ß){0,12}(\.[a-zA-Z0-9]{1,4})?",
            siblings in prop::collection::vec(r"(a|b| |copy|1|_|\PC){0,4}(\.jpg)?", 0..4),
        ) {
            let siblings: Vec<&str> = siblings.iter().map(String::as_str).collect();
            if let Some(plain) = without_copy_mark(&name, &siblings) {
                let (stem, extension) = split(&plain);
                prop_assert!(!stem.trim().is_empty());
                prop_assert!(plain.len() < name.len());
                prop_assert!(name.ends_with(extension));
                prop_assert_eq!(without_copy_mark(&plain, &siblings), None);
            }
        }
    }
}
