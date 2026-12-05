//! Standard bracket seeding order.

/// Seed placed at each first-round position of a bracket of `size` (a power of two).
/// Positions `2k` and `2k + 1` meet in first-round set `k`; the better seed comes first,
/// and the top two seeds can only meet in the final.
pub fn seed_positions(size: u32) -> Vec<u32> {
    debug_assert!(
        size.is_power_of_two(),
        "bracket size must be a power of two"
    );
    let mut order = vec![0];
    let mut len = 1;
    while len < size {
        len *= 2;
        order = order.iter().flat_map(|&s| [s, len - 1 - s]).collect();
    }
    order
}

/// Seed order (best first) for entrants with optional ladder ratings: rated entrants by
/// conservative rating ([`crate::glicko::conservative`]), higher first; then unrated entrants
/// in their given order. Ties keep the given order.
pub fn seed_by_rating<T: Clone>(entrants: &[(T, Option<crate::glicko::Rating>)]) -> Vec<T> {
    let mut rated: Vec<(usize, f64)> = entrants
        .iter()
        .enumerate()
        .filter_map(|(i, (_, r))| r.map(|r| (i, crate::glicko::conservative(r))))
        .collect();
    rated.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let unrated = entrants
        .iter()
        .enumerate()
        .filter(|(_, (_, r))| r.is_none())
        .map(|(i, _)| i);
    rated
        .into_iter()
        .map(|(i, _)| i)
        .chain(unrated)
        .map(|i| entrants[i].0.clone())
        .collect()
}

#[cfg(test)]
mod rating_tests {
    use super::*;
    use crate::glicko::Rating;

    #[test]
    fn rated_first_by_conservative_rating_then_unrated_in_order() {
        let r = |rating, rd| Some(Rating { rating, rd, vol: 0.06 });
        let order = seed_by_rating(&[
            ("new1", None),
            ("solid", r(1800.0, 50.0)),  // 1700
            ("lucky", r(1900.0, 150.0)), // 1600
            ("new2", None),
            ("mid", r(1650.0, 30.0)), // 1590
        ]);
        assert_eq!(order, ["solid", "lucky", "mid", "new1", "new2"]);
    }
}
