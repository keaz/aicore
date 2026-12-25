//! "Did you mean" support shared by the resolver and the type checker.
//!
//! [`closest_name`] picks the nearest candidate by edit distance from a symbol table
//! (locals, fields, functions, methods). The names of other languages are in
//! `crate::std_names`.

/// Edit distance counted in Unicode scalar values. Two neighbours in the wrong
/// order (`tset`) are one edit.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a_chars = a.chars().collect::<Vec<_>>();
    let b_chars = b.chars().collect::<Vec<_>>();
    let mut before_prev = vec![0usize; b_chars.len() + 1];
    let mut prev = (0..=b_chars.len()).collect::<Vec<_>>();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (curr[j] + 1).min(prev[j + 1] + 1).min(prev[j] + cost);
            if i > 0 && j > 0 && *ca == b_chars[j - 1] && a_chars[i - 1] == *cb {
                curr[j + 1] = curr[j + 1].min(before_prev[j - 1] + 1);
            }
        }
        std::mem::swap(&mut before_prev, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// Largest edit distance accepted for a name of this length: 1 for names
/// up to 4 characters, 2 up to 7, 3 beyond.
pub fn distance_limit(name: &str) -> usize {
    match name.chars().count() {
        0..=4 => 1,
        5..=7 => 2,
        _ => 3,
    }
}

/// The candidate closest to `name`, or `None` when nothing is within
/// [`distance_limit`]. A case-insensitive exact match wins. Ties go to the
/// lexicographically smallest candidate, so the result is deterministic.
/// `name` itself is never suggested, and neither is a name that only the compiler can write.
pub fn closest_name<'a, I>(name: &str, candidates: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let lowered = name.to_lowercase();
    let limit = distance_limit(name);
    let mut best: Option<(usize, &str)> = None;
    for candidate in candidates {
        let is_added = candidate.contains(crate::type_names::is_marker);
        if candidate == name || candidate.is_empty() || is_added {
            continue;
        }
        let candidate_lowered = candidate.to_lowercase();
        let distance = if candidate_lowered == lowered {
            0
        } else {
            edit_distance(&lowered, &candidate_lowered)
        };
        if distance > limit {
            continue;
        }
        let better = match best {
            None => true,
            Some((best_distance, best_name)) => {
                distance < best_distance || (distance == best_distance && candidate < best_name)
            }
        };
        if better {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_counts_insertions_deletions_and_substitutions() {
        assert_eq!(edit_distance("", ""), 0);
        assert_eq!(edit_distance("age", "agee"), 1);
        assert_eq!(edit_distance("count", "countr"), 1);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("tset", "test"), 1);
        assert_eq!(edit_distance("abcd", "badc"), 2);
        assert_eq!(edit_distance("é", "e"), 1);
    }

    #[test]
    fn closest_name_respects_the_length_limit_and_breaks_ties_by_name() {
        assert_eq!(
            closest_name("agee", ["name", "age"].iter().copied()),
            Some("age".to_string())
        );
        assert_eq!(closest_name("xyz", ["name", "age"].iter().copied()), None);
        // Equal distance, a swap is one edit too: the smaller name wins.
        assert_eq!(
            closest_name("cat", ["bat", "act", "cut"].iter().copied()),
            Some("act".to_string())
        );
        // Case-insensitive exact match wins over a closer-looking name.
        assert_eq!(
            closest_name("Count", ["count", "Coun"].iter().copied()),
            Some("count".to_string())
        );
        // The name itself is never suggested.
        assert_eq!(closest_name("age", ["age"].iter().copied()), None);
    }
}
