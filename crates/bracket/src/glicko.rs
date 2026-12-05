//! Glicko-2 ratings (Glickman, "Example of the Glicko-2 system", 2013).
//!
//! Pure arithmetic: the server decides what a rating period is, which results go into it and
//! where ratings are stored. Ratings are on the Glicko scale (1500 / 350 by default); the
//! internal Glicko-2 scale is used only inside [`update`].

use serde::{Deserialize, Serialize};

/// Glicko scale to Glicko-2 scale.
pub const SCALE: f64 = 173.7178;
/// Convergence tolerance of the volatility iteration (the paper's epsilon).
const EPSILON: f64 = 0.000_001;

/// A player's rating, deviation and volatility on the Glicko scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rating {
    pub rating: f64,
    pub rd: f64,
    pub vol: f64,
}

/// System constants.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Params {
    /// Constrains volatility change over time; 0.3 to 1.2 is sensible.
    pub tau: f64,
    pub initial_rating: f64,
    pub initial_rd: f64,
    pub initial_vol: f64,
    /// Deviation never grows above this (an idle player returns to "unknown", not beyond).
    pub max_rd: f64,
    /// Deviation never falls below this, so a rating can always move.
    pub min_rd: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            tau: 0.5,
            initial_rating: 1500.0,
            initial_rd: 350.0,
            initial_vol: 0.06,
            max_rd: 350.0,
            min_rd: 30.0,
        }
    }
}

impl Params {
    pub fn initial(&self) -> Rating {
        Rating {
            rating: self.initial_rating,
            rd: self.initial_rd,
            vol: self.initial_vol,
        }
    }
}

/// One result in a rating period: the opponent's rating before the period and the score
/// (1 win, 0.5 draw, 0 loss).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub opponent: Rating,
    pub score: f64,
}

fn g(phi: f64) -> f64 {
    1.0 / (1.0 + 3.0 * phi * phi / (std::f64::consts::PI * std::f64::consts::PI)).sqrt()
}

fn expected(mu: f64, mu_j: f64, phi_j: f64) -> f64 {
    1.0 / (1.0 + (-g(phi_j) * (mu - mu_j)).exp())
}

/// The rating after one rating period with `outcomes`. With no outcomes only the deviation
/// grows (step 6 of the paper), as [`idle`] for one period.
pub fn update(player: Rating, outcomes: &[Outcome], params: &Params) -> Rating {
    if outcomes.is_empty() {
        return idle(player, 1.0, params);
    }
    let mu = (player.rating - 1500.0) / SCALE;
    let phi = player.rd / SCALE;
    let sigma = player.vol;

    let mut v_inv = 0.0;
    let mut delta_sum = 0.0;
    for o in outcomes {
        let mu_j = (o.opponent.rating - 1500.0) / SCALE;
        let phi_j = o.opponent.rd / SCALE;
        let e = expected(mu, mu_j, phi_j);
        let gj = g(phi_j);
        v_inv += gj * gj * e * (1.0 - e);
        delta_sum += gj * (o.score - e);
    }
    let v = 1.0 / v_inv;
    let delta = v * delta_sum;

    // Step 5: the new volatility (Illinois algorithm).
    let a = (sigma * sigma).ln();
    let tau = params.tau;
    let f = |x: f64| {
        let ex = x.exp();
        let num = ex * (delta * delta - phi * phi - v - ex);
        let den = 2.0 * (phi * phi + v + ex).powi(2);
        num / den - (x - a) / (tau * tau)
    };
    let mut big_a = a;
    let mut big_b = if delta * delta > phi * phi + v {
        (delta * delta - phi * phi - v).ln()
    } else {
        let mut k = 1.0;
        while f(a - k * tau) < 0.0 {
            k += 1.0;
        }
        a - k * tau
    };
    let mut f_a = f(big_a);
    let mut f_b = f(big_b);
    let mut guard = 0;
    while (big_b - big_a).abs() > EPSILON && guard < 1000 {
        let big_c = big_a + (big_a - big_b) * f_a / (f_b - f_a);
        let f_c = f(big_c);
        if f_c * f_b <= 0.0 {
            big_a = big_b;
            f_a = f_b;
        } else {
            f_a /= 2.0;
        }
        big_b = big_c;
        f_b = f_c;
        guard += 1;
    }
    let new_sigma = (big_a / 2.0).exp();

    // Steps 6 and 7.
    let phi_star = (phi * phi + new_sigma * new_sigma).sqrt();
    let new_phi = 1.0 / (1.0 / (phi_star * phi_star) + 1.0 / v).sqrt();
    let new_mu = mu + new_phi * new_phi * delta_sum;

    Rating {
        rating: new_mu * SCALE + 1500.0,
        rd: (new_phi * SCALE).clamp(params.min_rd, params.max_rd),
        vol: new_sigma,
    }
}

/// The rating after `periods` rating periods without games: the deviation grows by the
/// volatility per period, capped at `max_rd`. Fractional periods are allowed.
pub fn idle(player: Rating, periods: f64, params: &Params) -> Rating {
    if periods <= 0.0 {
        return player;
    }
    let phi = player.rd / SCALE;
    let phi_new = (phi * phi + periods * player.vol * player.vol).sqrt();
    Rating {
        rd: (phi_new * SCALE).min(params.max_rd),
        ..player
    }
}

/// The chance that `a` beats `b` (both deviations count).
pub fn win_probability(a: Rating, b: Rating) -> f64 {
    let mu_a = (a.rating - 1500.0) / SCALE;
    let mu_b = (b.rating - 1500.0) / SCALE;
    let phi = ((a.rd / SCALE).powi(2) + (b.rd / SCALE).powi(2)).sqrt();
    expected(mu_a, mu_b, phi)
}

/// A conservative display or seeding value: `rating - 2 * rd` (about 95% sure the player is
/// at least this good).
pub fn conservative(r: Rating) -> f64 {
    r.rating - 2.0 * r.rd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glickman_paper_example() {
        let params = Params {
            tau: 0.5,
            min_rd: 0.0,
            ..Params::default()
        };
        let player = Rating {
            rating: 1500.0,
            rd: 200.0,
            vol: 0.06,
        };
        let opp = |rating, rd| Rating {
            rating,
            rd,
            vol: 0.06,
        };
        let after = update(
            player,
            &[
                Outcome { opponent: opp(1400.0, 30.0), score: 1.0 },
                Outcome { opponent: opp(1550.0, 100.0), score: 0.0 },
                Outcome { opponent: opp(1700.0, 300.0), score: 0.0 },
            ],
            &params,
        );
        assert!((after.rating - 1464.06).abs() < 0.01, "{after:?}");
        assert!((after.rd - 151.52).abs() < 0.01, "{after:?}");
        assert!((after.vol - 0.05999).abs() < 0.00001, "{after:?}");
    }

    #[test]
    fn idle_grows_rd_up_to_the_cap() {
        let p = Params::default();
        let r = Rating { rating: 1700.0, rd: 50.0, vol: 0.06 };
        let one = idle(r, 1.0, &p);
        assert!(one.rd > 50.0 && one.rd < 52.0, "{one:?}");
        assert_eq!(one.rating, 1700.0);
        assert_eq!(idle(r, 1e9, &p).rd, 350.0);
        assert_eq!(update(r, &[], &p), one);
    }

    #[test]
    fn winner_gains_loser_drops() {
        let p = Params::default();
        let a = p.initial();
        let b = p.initial();
        let a2 = update(a, &[Outcome { opponent: b, score: 1.0 }], &p);
        let b2 = update(b, &[Outcome { opponent: a, score: 0.0 }], &p);
        assert!(a2.rating > 1500.0 && b2.rating < 1500.0);
        assert!((a2.rating - 1500.0 + b2.rating - 1500.0).abs() < 1e-6);
        assert!(win_probability(a2, b2) > 0.5);
        assert!(conservative(a2) < a2.rating);
    }
}
