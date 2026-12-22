//! Sharing and taxing whole amounts so that the parts always add up to the total.

const MILLION: i128 = 1_000_000;

/// `amount * part / whole`, rounded to the nearest unit, halves away from zero.
pub fn part(amount: i64, part: i64, whole: i64) -> i64 {
    let (n, d) = (i128::from(amount) * i128::from(part), i128::from(whole));
    if d == 0 {
        return 0;
    }
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    ((n.abs() * 2 + d) / (d * 2) * n.signum()) as i64
}

/// Splits a total by weight. The parts add up to the total to the last unit, and no part
/// is more than one unit away from its exact share.
pub fn spread(total: i64, weights: &[i64]) -> Vec<i64> {
    let sum: i128 = weights.iter().map(|w| i128::from(*w)).sum();
    if sum == 0 {
        // Nothing to go by, so the first one carries it.
        return weights.iter().enumerate().map(|(n, _)| if n == 0 { total } else { 0 }).collect();
    }
    let exact: Vec<i128> = weights.iter().map(|w| i128::from(total) * i128::from(*w) * sum.signum()).collect();
    let size = sum.abs();
    let mut parts: Vec<i64> = exact.iter().map(|e| e.div_euclid(size) as i64).collect();
    let missing = (i128::from(total) - parts.iter().map(|p| i128::from(*p)).sum::<i128>()) as usize;
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|n| (std::cmp::Reverse(exact[*n].rem_euclid(size)), *n));
    for n in order.into_iter().take(missing) {
        parts[n] += 1;
    }
    parts
}

/// The tax on an amount for each rate in millionths, and the amount without tax.
/// When prices include tax, the net and the taxes add up to the amount given.
pub fn taxes(amount: i64, rates: &[i32], included: bool) -> (i64, Vec<i64>) {
    let million = MILLION as i64;
    if !included {
        return (amount, rates.iter().map(|r| part(amount, i64::from(*r), million)).collect());
    }
    let sum: i64 = rates.iter().map(|r| i64::from(*r)).sum();
    let net = part(amount, million, million + sum);
    let weights: Vec<i64> = rates.iter().map(|r| i64::from(*r)).collect();
    (net, spread(amount - net, &weights))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn known_amounts() {
        assert_eq!(part(12_900, 19, 31), 7_906);
        assert_eq!((part(1, 1, 2), part(-1, 1, 2), part(5, 0, 7)), (1, -1, 0));
        assert_eq!(spread(100, &[1, 1, 1]), [34, 33, 33]);
        assert_eq!(spread(1_145, &[12_900, -2_000]), [1_355, -210]);
        // 4.5 percent and 4.375 percent on 129.00
        assert_eq!(taxes(12_900, &[45_000, 43_750], false), (12_900, vec![581, 564]));
        assert_eq!(taxes(12_000, &[200_000], true), (10_000, vec![2_000]));
        assert_eq!(taxes(999, &[], true), (999, vec![]));
    }

    const MOST: i64 = 1_000_000_000_000;
    proptest! {
        #[test]
        fn a_spread_adds_up_and_is_fair(total in -MOST..MOST, weights in prop::collection::vec(0i64..MOST, 1..40)) {
            let parts = spread(total, &weights);
            prop_assert_eq!(parts.iter().sum::<i64>(), total);
            let sum: i128 = weights.iter().map(|w| *w as i128).sum();
            if sum > 0 {
                for (p, w) in parts.iter().zip(&weights) {
                    prop_assert!((*p as i128 * sum - total as i128 * *w as i128).abs() < sum);
                }
            }
        }

        #[test]
        fn a_spread_over_charges_and_discounts_adds_up(total in 0..MOST, plus in prop::collection::vec(1i64..MOST, 1..9), minus in prop::collection::vec(-MOST..0i64, 0..9)) {
            let weights: Vec<i64> = plus.into_iter().chain(minus).collect();
            prop_assert_eq!(spread(total, &weights).iter().sum::<i64>(), total);
        }

        #[test]
        fn tax_inside_a_price_never_changes_the_price(amount in 0..MOST, rates in prop::collection::vec(0i32..500_000, 0..5)) {
            let (net, taxes) = taxes(amount, &rates, true);
            prop_assert_eq!(net + taxes.iter().sum::<i64>(), amount);
            prop_assert!(net >= 0 && taxes.iter().all(|t| *t >= 0));
        }

        #[test]
        fn tax_on_top_is_within_half_a_unit_of_exact(amount in 0..MOST, rate in 0i32..1_000_000) {
            let (net, t) = taxes(amount, &[rate], false);
            prop_assert_eq!(net, amount);
            prop_assert!((t[0] as i128 * MILLION - amount as i128 * rate as i128).abs() * 2 <= MILLION);
        }
    }
}
