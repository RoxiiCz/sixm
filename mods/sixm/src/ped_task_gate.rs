//! A missing reply cannot prove that a synced ped is ready for a new task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Condition {
    Present,
    DeadOrDying,
    Ragdoll,
    Falling,
    GettingUp,
}
const CHECKS: [(Condition, bool); 5] = [
    (Condition::Present, true),
    (Condition::DeadOrDying, false),
    (Condition::Ragdoll, false),
    (Condition::Falling, false),
    (Condition::GettingUp, false),
];

pub(super) fn block(mut ask: impl FnMut(Condition) -> Option<bool>) -> Option<&'static str> {
    CHECKS.into_iter().find_map(|(condition, expected)| match ask(condition) {
        Some(value) if value == expected => None,
        None => Some("unreadable"),
        Some(_) => Some(match condition {
            Condition::Present => "missing",
            Condition::DeadOrDying => "dead_or_dying",
            Condition::Ragdoll => "ragdoll",
            Condition::Falling => "falling",
            Condition::GettingUp => "getting_up",
        }),
    })
}

#[cfg(test)]
fn ready(ask: impl FnMut(Condition) -> Option<bool>) -> bool {
    block(ask).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fully_confirmed_peds_are_tasked() {
        assert!(ready(|c| Some(c == Condition::Present)));
        for (missing, _) in CHECKS {
            assert!(!ready(|c| (c != missing).then_some(c == Condition::Present)));
        }
    }

    #[test]
    fn confirmed_blockers_stop_before_later_checks() {
        for (index, (blocked, expected)) in CHECKS.into_iter().enumerate() {
            let mut calls = Vec::new();
            assert!(!ready(|c| {
                calls.push(c);
                Some(if c == blocked { !expected } else { c == Condition::Present })
            }));
            assert_eq!(calls.len(), index + 1);
        }
    }
}
