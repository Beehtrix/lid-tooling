//! The spec ID numbering scheme: which prefix a spec file uses and which ID
//! comes next in a sequence.
//!
//! An ID such as `AUTH-UI-003` is a prefix (`AUTH-UI`) and a final all-digit
//! number (`003`). IDs are never reused, so the next ID is the highest number
//! plus one, not the first gap.

use std::collections::HashMap;
use std::path::Path;

use crate::checks::path_coherent_prefix::derive_prefix;
use crate::model::SpecId;

/// Width used for the first ID of a sequence that has none yet.
const DEFAULT_WIDTH: usize = 3;

/// Split `id` into its prefix and its final all-digit part, if it has one.
fn split_number(id: &str) -> Option<(&str, &str)> {
    let (prefix, number) = id.rsplit_once('-')?;
    (!prefix.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then_some((prefix, number))
}

/// The prefix a spec file's next ID should use.
///
/// In order of priority:
/// 1. `declared`, the file's `prefix:` frontmatter, when not blank;
/// 2. `design`, the `prefix:` of the design doc in the file's folder;
/// 3. the prefix that occurs most often among `file_ids`, the IDs in the
///    file in line order; a tie goes to the prefix of the last of them;
/// 4. the prefix derived from the path (`docs/intent/auth/ui/…` → `AUTH-UI`);
/// 5. the file name without `-specs.md`, uppercased.
#[must_use]
pub fn infer_file_prefix(
    declared: Option<&str>,
    design: Option<&str>,
    file_ids: &[SpecId],
    root: &Path,
    path: &Path,
) -> Option<String> {
    for p in [declared, design] {
        if let Some(p) = p.map(str::trim).filter(|p| !p.is_empty()) {
            return Some(p.to_owned());
        }
    }
    if let Some(p) = most_frequent_prefix(file_ids) {
        return Some(p.to_owned());
    }
    if let Some(p) = derive_prefix(root, path) {
        return Some(p);
    }
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix("-specs.md")?;
    (!stem.is_empty()).then(|| stem.to_uppercase())
}

fn most_frequent_prefix(ids: &[SpecId]) -> Option<&str> {
    let prefixes: Vec<&str> = ids
        .iter()
        .filter_map(|id| split_number(id.as_str()).map(|(p, _)| p))
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for p in &prefixes {
        *counts.entry(p).or_default() += 1;
    }
    let max = counts.values().copied().max()?;
    // The last line is what the author is continuing, so it breaks ties.
    prefixes.iter().rev().find(|p| counts[*p] == max).copied()
}

/// Whether `prefix` can start spec IDs: `<prefix>-001` is a valid ID whose
/// whole prefix is `prefix` (`AUTH`, `PAYMENT-GATEWAY`; not `auth` or `AUTH-`).
#[must_use]
pub fn is_valid_prefix(prefix: &str) -> bool {
    SpecId::parse(&format!("{prefix}-001")).is_ok_and(|id| id.prefix() == Some(prefix))
}

/// The `next:` high-water mark in a specs file's frontmatter: `Ok(None)`
/// when there is none, and `Err` with the value as written when it is not a
/// whole number (`next: 43 # keep`).
///
/// # Errors
/// The value as written, when it is present but not a whole number.
pub fn recorded_next(specs_text: &str) -> Result<Option<u64>, String> {
    match crate::parse::markdown::frontmatter_value(specs_text, "next") {
        None => Ok(None),
        Some(v) => v.parse::<u64>().map(Some).map_err(|_| v),
    }
}

/// `id`, or the specs file's `next:` high-water mark when that is higher.
///
/// `specs_text` is the specs file's content; its frontmatter `next: <n>`
/// records the highest number issued plus one, so an ID that was deleted is
/// not offered again. The result keeps `id`'s prefix and zero-padding width.
/// `None` when `next:` is not a whole number ([`recorded_next`]): no ID is
/// offered rather than one that may be below the mark.
#[must_use]
pub fn at_least_recorded_next(id: SpecId, specs_text: &str) -> Option<SpecId> {
    let Some(floor) = recorded_next(specs_text).ok()? else {
        return Some(id);
    };
    let (prefix, digits) = split_number(id.as_str())?;
    let n: u64 = digits.parse().ok()?;
    if n >= floor {
        return Some(id);
    }
    let width = digits.len();
    SpecId::parse(&format!("{prefix}-{floor:0width$}")).ok()
}

/// The next ID in the sequence `<prefix>-<digits>`, given every ID in use.
///
/// Only IDs of exactly that form count: with prefix `AUTH`, `AUTH-UI-003`
/// belongs to another sequence. The number is zero-padded to the width of
/// the widest existing number (3 when there is none) and grows past it when
/// it must. Returns `None` when the result is not a valid spec ID, for
/// example with a lowercase prefix.
#[must_use]
pub fn next_spec_id<'a>(
    prefix: &str,
    existing: impl IntoIterator<Item = &'a SpecId>,
) -> Option<SpecId> {
    let mut highest: u64 = 0;
    let mut width = 0;
    for id in existing {
        let Some((p, number)) = split_number(id.as_str()) else {
            continue;
        };
        if p != prefix {
            continue;
        }
        // An unparseable number is longer than u64; nothing can follow it.
        let n: u64 = number.parse().ok()?;
        highest = highest.max(n);
        width = width.max(number.len());
    }
    let width = if width == 0 { DEFAULT_WIDTH } else { width };
    let next = highest.checked_add(1)?;
    SpecId::parse(&format!("{prefix}-{next:0width$}")).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ids(list: &[&str]) -> Vec<SpecId> {
        list.iter().map(|s| SpecId::parse(s).unwrap()).collect()
    }

    // @spec CORE-036
    #[test]
    fn a_malformed_next_offers_no_id() {
        let id = SpecId::parse("AUTH-005").unwrap();
        assert_eq!(
            recorded_next("---\nnext: 43 # keep\n---\n"),
            Err("43 # keep".to_owned())
        );
        assert_eq!(recorded_next("---\nnext: 43\n---\n"), Ok(Some(43)));
        assert_eq!(recorded_next("# no frontmatter\n"), Ok(None));
        assert_eq!(
            at_least_recorded_next(id, "---\nnext: 43 # keep\n---\n"),
            None
        );
    }

    fn next(prefix: &str, list: &[&str]) -> Option<String> {
        next_spec_id(prefix, &ids(list)).map(|id| id.as_str().to_owned())
    }

    #[test]
    fn next_is_highest_plus_one_not_the_first_gap() {
        assert_eq!(
            next("AUTH", &["AUTH-001", "AUTH-002", "AUTH-004"]).as_deref(),
            Some("AUTH-005")
        );
    }

    #[test]
    fn nested_sequences_are_separate() {
        assert_eq!(
            next("AUTH", &["AUTH-UI-003", "AUTH-002"]).as_deref(),
            Some("AUTH-003")
        );
        assert_eq!(
            next(
                "AUTH-UI",
                &["AUTH-UI-001", "AUTH-UI-002", "AUTH-UI-003", "AUTH-009"]
            )
            .as_deref(),
            Some("AUTH-UI-004")
        );
    }

    #[test]
    fn width_follows_the_existing_ids() {
        assert_eq!(
            next("AUTH", &["AUTH-1", "AUTH-2", "AUTH-3"]).as_deref(),
            Some("AUTH-4")
        );
        assert_eq!(next("AUTH", &["AUTH-999"]).as_deref(), Some("AUTH-1000"));
        assert_eq!(next("AUTH", &[]).as_deref(), Some("AUTH-001"));
        assert_eq!(next("AUTH", &["BILL-0042"]).as_deref(), Some("AUTH-001"));
    }

    #[test]
    fn width_is_the_widest_existing_number() {
        assert_eq!(
            next("AUTH", &["AUTH-0099", "AUTH-7"]).as_deref(),
            Some("AUTH-0100")
        );
        assert_eq!(
            next("AUTH", &["AUTH-7", "AUTH-0099"]).as_deref(),
            Some("AUTH-0100")
        );
    }

    #[test]
    fn invalid_prefix_gives_none() {
        assert_eq!(next("auth", &[]), None);
        assert_eq!(next("", &[]), None);
    }

    fn infer(declared: Option<&str>, list: &[&str], rel: &str) -> Option<String> {
        let root = PathBuf::from("/repo");
        infer_file_prefix(declared, None, &ids(list), &root, &root.join(rel))
    }

    #[test]
    fn declared_prefix_wins_over_ids() {
        let p = infer(
            Some(" BILL "),
            &["AUTH-001"],
            "docs/intent/auth/auth-specs.md",
        );
        assert_eq!(p.as_deref(), Some("BILL"));
    }

    #[test]
    fn blank_declared_prefix_is_ignored() {
        let p = infer(Some("  "), &["AUTH-001"], "docs/intent/x/x-specs.md");
        assert_eq!(p.as_deref(), Some("AUTH"));
    }

    #[test]
    fn most_frequent_prefix_wins() {
        let p = infer(
            None,
            &["AUTH-001", "AUTH-002", "BILL-001"],
            "docs/intent/x/x-specs.md",
        );
        assert_eq!(p.as_deref(), Some("AUTH"));
    }

    #[test]
    fn tie_goes_to_the_last_line() {
        let p = infer(None, &["AUTH-001", "BILL-001"], "docs/intent/x/x-specs.md");
        assert_eq!(p.as_deref(), Some("BILL"));
    }

    #[test]
    fn no_ids_falls_back_to_the_path() {
        let p = infer(None, &[], "docs/intent/auth/ui/ui-specs.md");
        assert_eq!(p.as_deref(), Some("AUTH-UI"));
    }

    #[test]
    fn file_directly_in_intent_uses_its_stem() {
        let p = infer(None, &[], "docs/intent/x-specs.md");
        assert_eq!(p.as_deref(), Some("X"));
    }
}
