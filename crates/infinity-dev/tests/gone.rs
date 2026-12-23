// SPDX-License-Identifier: AGPL-3.0-or-later
//! Somebody deletes their account: what the network kept of them goes too.

mod common;

use common::{Player, network};
use infinity::code;
use infinity::run::Told;
use infinity::scores::{Heard, Line, Which};

/// The names on the board, as this player reads them.
fn names(p: &mut Player) -> Vec<String> {
    assert_eq!(p.inf.scores_ask("best", Which::All, 1, 10), code::WAIT);
    let there = |t: &Told| matches!(t, Told::Scores(Heard::Rows { error: code::OK, .. }));
    p.until("the rows", |p| p.told.iter().any(there));
    p.told.retain(|t| !there(t));
    p.inf.scores().0.into_iter().map(|r| r.line.name).collect()
}

#[test]
#[ignore = "needs an Identity service that says whose account is gone"]
fn results_go_a_day_after_the_account() {
    let (mut ann, mut bob) = (Player::new(0), Player::new(1));
    for (p, score) in [(&mut ann, 9), (&mut bob, 4)] {
        let line = Line { id: p.inf.me().id, name: p.name.clone(), score, also: [0; 4], info: vec![] };
        assert_eq!(p.inf.report("best", None, vec![line]), code::WAIT);
        p.until("it counts", |p| {
            p.told.iter().any(|t| matches!(t, Told::Scores(Heard::Counted { error: code::OK, .. })))
        });
    }
    assert_eq!(names(&mut bob), ["Player-0", "Player-1"]);
    assert!(network().delete("Player-0"));
    assert_eq!(network().forget_gone(0), Ok(0), "she may take it back");
    assert_eq!(names(&mut bob).len(), 2);
    assert_eq!(network().forget_gone(infinity_scores::gone::WAIT + 60), Ok(1));
    assert_eq!(names(&mut bob), ["Player-1"]);
}
