//! Copy marks in file names: Explorer's ` (1)` and ` - Copy`, and other systems' equivalents.

/// `name` (a file name with its extension) without its copy mark, or `None`
/// when it has none.
///
/// Some marks are plain numbers a camera could have written (`IMG_1`,
/// `holiday 2`): those count only when `siblings`, the other names in the
/// group, hold the name without the mark.
pub fn without_copy_mark(name: &str, siblings: &[&str]) -> Option<String> {
    let _ = (name, siblings);
    todo!()
}
