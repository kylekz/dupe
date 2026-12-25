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

/// `name` (a file name with its extension) without its copy mark, or `None`
/// when it has none.
///
/// Explorer's own marks, ` (1)` and ` - Copy` in any language, always count. Every
/// other one could belong to the name: a camera wrote `IMG_1`, a person `holiday 2`
/// or `passport copy`. Those count only when `siblings`, the other names in the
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

/// The names a few numbers before and after `name`, when a number is all that `plain`
/// leaves out of it.
///
/// Explorer numbers screenshots and the files of a batch rename the way it numbers
/// copies, so `Holiday (12).jpg` with a `Holiday (11).jpg` beside it may be the twelfth
/// photo of a holiday and no copy at all. A few, because clean-ups leave gaps.
pub(crate) fn series_neighbours(name: &str, plain: &str) -> Vec<String> {
    let (stem, extension) = split(name);
    let (plain, _) = split(plain);
    if mark_with_number(stem).is_none_or(|mark| mark.plain != plain) {
        return Vec::new();
    }
    let mark = &stem[plain.len()..];
    let digits = mark.trim_matches(|c: char| !c.is_ascii_digit());
    let Some(number) = count(digits) else {
        return Vec::new();
    };
    (number.saturating_sub(5).max(1)..=number + 5)
        .filter(|&other| other != number)
        .map(|other| {
            let mark = mark.replace(digits, &other.to_string());
            format!("{plain}{mark}{extension}")
        })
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
#[derive(Clone, Copy)]
struct Mark<'a> {
    plain: &'a str,
    /// Explorer's own. Otherwise a sibling must have the plain name.
    sure: bool,
}

fn without_last_mark<'a>(stem: &'a str, siblings: &Stems) -> Option<&'a str> {
    let stem = stem.trim_end();
    let number = mark_with_number(stem);
    // `x - Copy (2)` is one mark, so what is behind the number is looked for first.
    [Some(stem), number.map(|mark| mark.plain)]
        .into_iter()
        .flatten()
        .flat_map(|stem| marks_with_word(stem).chain(computer_name(stem)))
        .chain(marks_in_front(stem))
        .chain(word_in_brackets(stem))
        .chain(number)
        .find(|mark| mark.sure || siblings.hold(mark.plain))
        .map(|mark| mark.plain)
        .filter(|plain| is_usable(plain))
}

/// Whether a file can have this name: Windows keeps some for devices, whatever
/// follows the first dot.
fn is_usable(stem: &str) -> bool {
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
    let only_dots = stem.chars().all(|c| c == '.' || c.is_whitespace());
    !only_dots && !port && !["con", "prn", "aux", "nul"].contains(&base.as_str())
}

/// Explorer's `x (2)`, and maybe `x(2)`, `x[2]`, `x_2`, `x-2`, `x~2`, `x 2`.
fn mark_with_number(stem: &str) -> Option<Mark<'_>> {
    let round = in_brackets(stem, '(', ')');
    let (head, number) = round
        .or_else(|| in_brackets(stem, '[', ']'))
        .or_else(|| stem.rsplit_once(['_', '-', '~', ' ']))?;
    count(number)?;
    Some(Mark {
        plain: head.trim_end(),
        sure: round.is_some() && head.ends_with(char::is_whitespace),
    })
}

/// Explorer's `x - Copy` in any language, and maybe `x copy`, `x_copy`, `x-copy`.
fn marks_with_word(stem: &str) -> impl Iterator<Item = Mark<'_>> {
    COPY_WORDS.iter().filter_map(move |word| {
        let head = strip_word_at_end(stem, word)?;
        let explorer = [" - ", " – ", " — "]
            .iter()
            .find_map(|dash| head.strip_suffix(dash));
        Some(Mark {
            plain: explorer
                .or_else(|| head.strip_suffix([' ', '_', '-']))?
                .trim_end(),
            sure: explorer.is_some(),
        })
    })
}

/// Maybe Google Drive's `Copy of x` and Windows XP's `Copy (2) of x`: the plain name
/// starts up to two words after the first.
fn marks_in_front(stem: &str) -> impl Iterator<Item = Mark<'_>> {
    COPY_WORDS
        .iter()
        .filter_map(move |word| strip_word_at_start(stem, word)?.strip_prefix(' '))
        .flat_map(|rest| {
            std::iter::successors(Some(rest), |rest| Some(rest.split_once(' ')?.1)).take(3)
        })
        .map(|plain| Mark { plain, sure: false })
}

/// Maybe `x (copy)`, as on Linux, and Dropbox's `x (Sam's conflicted copy 2024-08-17)`.
fn word_in_brackets(stem: &str) -> Option<Mark<'_>> {
    let (head, inside) = in_brackets(stem, '(', ')')?;
    inside
        .split_whitespace()
        .any(|text| COPY_WORDS.iter().any(|word| same(word, text)))
        .then(|| Mark {
            plain: head.trim_end(),
            sure: false,
        })
}

/// Maybe OneDrive's `x-DESKTOP-7Q2KABC`, for a file that two computers changed.
fn computer_name(stem: &str) -> Option<Mark<'_>> {
    let (plain, id) = stem
        .rsplit_once("-DESKTOP-")
        .or_else(|| stem.rsplit_once("-LAPTOP-"))?;
    let made_up = (7..=8).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
    made_up.then_some(Mark { plain, sure: false })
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
        assert_eq!(
            unmarked("a - Copy (2) (1).jpg", &Stems::of(&[""])),
            ["a - Copy (2).jpg", "a.jpg"]
        );
    }

    /// Two programs changed one file at a time: Dropbox in two languages, and OneDrive.
    #[test]
    fn conflict_copies() {
        for name in [
            "beach (Sam's conflicted copy 2024-08-17).jpg",
            "beach (In Konflikt stehende Kopie von Sam 2024-08-17).jpg",
            "beach-DESKTOP-7Q2KABC.jpg",
            "beach-LAPTOP-7Q2KABCD-2.jpg",
        ] {
            stays(name, &["IMG_1.jpg"]);
            assert_eq!(
                without_copy_mark(name, &["beach.jpg"]).as_deref(),
                Some("beach.jpg"),
                "{name}"
            );
        }
    }

    /// People name scans and photos of papers so.
    #[test]
    fn a_picture_of_a_copy_keeps_its_name() {
        for name in [
            "passport copy.jpg",
            "Copy of passport.jpg",
            "hard copy.jpg",
            "Contract (signed copy).jpg",
        ] {
            stays(name, &["IMG-20240817-WA0007.jpg"]);
        }
    }

    #[test]
    fn dots_alone_are_no_name() {
        stays(". (1)", &[]);
        stays(".. (1).jpg", &[]);
    }

    #[test]
    fn other_marks_need_a_sibling_with_the_plain_name() {
        for name in [
            "beach copy.jpg",
            "beach copy 2.jpg",
            "beach (copy).jpg",
            "beach (another copy).jpg",
            "beach (Copy 2).jpg",
            "Copy of beach.jpg",
            "Copy (2) of beach.jpg",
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
            " - Copy (2).jpg",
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
            series_neighbours("Holiday (3).jpg", "Holiday.jpg"),
            [1, 2, 4, 5, 6, 7, 8].map(|n| format!("Holiday ({n}).jpg"))
        );
        let neighbours = series_neighbours("scan_12.jpg", "scan.jpg");
        assert_eq!((neighbours.len(), &*neighbours[0]), (10, "scan_7.jpg"));
        for (name, plain) in [
            // The mark is not the number, or not the number alone.
            ("Copy of scan_12.jpg", "scan_12.jpg"),
            ("Holiday - Copy (2).jpg", "Holiday.jpg"),
            ("Holiday - Copy.jpg", "Holiday.jpg"),
        ] {
            assert!(series_neighbours(name, plain).is_empty(), "{name}");
        }
    }

    const SURE_MARKS: [&str; 6] = [
        " (1)",
        " (12)",
        " - Copy",
        " - Copy (2)",
        " - Kopie",
        " — копия",
    ];

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(1500) })]

        #[test]
        fn any_stack_of_marks_comes_off(
            base in "[A-Za-zÀ-ÿ][A-Za-zÀ-ÿ_]{0,8}[A-Za-zÀ-ÿ]",
            marks in prop::collection::vec(prop::sample::select(SURE_MARKS.to_vec()), 1..5),
            extension in prop::sample::select(vec!["jpg", "JPG", "Heic", "mp4"]),
        ) {
            prop_assume!(!COPY_WORDS.contains(&folded(&base).as_str()) && is_usable(&base));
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
