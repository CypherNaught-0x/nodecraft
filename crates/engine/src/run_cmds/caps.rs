//! Whether a run stays well clear of the spending caps, for one that starts without a question (#1261).
use super::{BudgetState, UsageSnapshot, spent_so_far};
use crate::Session;
use nodecraft_types::Money;

/// How much of a cap may be used up once such a run is counted, in fifths: past that the person sees
/// the price first.
const FIFTHS: u128 = 4;

/// Whether `run`, on top of all that was spent and is under way, leaves at least a fifth of every
/// spending cap that adds up. One that costs nothing does; so does any run where nothing is capped.
/// What one job may cost doesn't add up, and a quote over it isn't allowed at all.
pub fn is_far_from_caps(session: &Session, run: Money) -> bool {
    let Some(budget) = session.resource::<BudgetState>() else { return false };
    if run.micros == 0 {
        return true;
    }
    let spent = spent_so_far(budget, session.resource::<UsageSnapshot>(), session.resource::<crate::spending::Outside>(), session.document().id());
    let caps = [
        (budget.budgets.launch, &spent.session),
        (budget.budgets.session, &spent.session),
        (budget.budgets.project, &spent.project),
        (budget.budgets.this_project, &spent.this_project),
    ];
    caps.into_iter().filter_map(|(cap, spent)| Some((cap?, spent))).all(|(cap, spent)| {
        let before = spent.get(&cap.currency).map_or(0, |spent| spent.micros);
        let after = u128::from(before).saturating_add(u128::from(run.micros));
        cap.currency == run.currency && after.saturating_mul(5) <= u128::from(cap.micros).saturating_mul(FIFTHS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::{Budgets, Spent};
    use nodecraft_types::{Currency, ProjectId};

    fn usd(micros: u64) -> Money {
        Money::new(Currency::USD, micros)
    }

    #[test]
    fn a_run_leaves_a_fifth_of_every_cap() {
        let project = nodecraft_graph::Project::new(ProjectId::from_bytes([1; 16]), "p").unwrap();
        let mut session = Session::new(project).unwrap();
        assert!(!is_far_from_caps(&session, usd(1)), "without the caps nothing is known");
        let set = |session: &mut Session, budgets: Budgets, spent: u64| {
            let spent = Spent { session: [(Currency::USD, usd(spent))].into(), project: [(Currency::USD, usd(spent))].into(), ..Default::default() };
            session.swap_resource(Some(BudgetState { budgets, spent }));
        };
        set(&mut session, Budgets::default(), 1_000_000);
        assert!(is_far_from_caps(&session, usd(u64::MAX)), "nothing is capped");
        for budgets in [
            Budgets { session: Some(usd(100)), ..Default::default() },
            Budgets { project: Some(usd(100)), ..Default::default() },
            Budgets { launch: Some(usd(100)), ..Default::default() },
        ] {
            set(&mut session, budgets.clone(), 70);
            assert!(is_far_from_caps(&session, usd(10)) && !is_far_from_caps(&session, usd(11)), "{budgets:?}");
            assert!(!is_far_from_caps(&session, Money::new(Currency::EUR, 1)), "another currency can't be compared");
            set(&mut session, budgets, 200);
            assert!(is_far_from_caps(&session, usd(0)), "a free run adds nothing");
        }
        set(&mut session, Budgets { this_project: Some(usd(100)), ..Default::default() }, 1_000);
        assert!(is_far_from_caps(&session, usd(80)) && !is_far_from_caps(&session, usd(81)), "this project spent nothing");
    }
}
