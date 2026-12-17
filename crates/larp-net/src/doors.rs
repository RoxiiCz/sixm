//! Messages for door interaction rules and break-in reports.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const SNAPSHOT: &str = "sixm:doors_interact1";
pub const BREACH: &str = "sixm:door_breach1";
pub const LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interact {
    Disabled,
    Pick,
    PickAndBreach,
}

impl Interact {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Pick => "pick",
            Self::PickAndBreach => "pick_and_breach",
        }
    }

    pub fn allows(self, kind: BreachKind) -> bool {
        matches!(
            (self, kind),
            (Self::PickAndBreach, _) | (Self::Pick, BreachKind::Pick)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub interact: Option<Interact>,
    pub report: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreachKind {
    Pick,
    Force,
    /// A Snap Gun carrier at a door that also offers forcing: the game's
    /// door record changes the same way for both.
    Unknown,
}

impl BreachKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Force => "force",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    id: String,
    how: BreachKind,
}

pub fn parse_report(args: &[serde_json::Value]) -> Option<(u64, BreachKind)> {
    let [report] = args else { return None };
    let report = Report::deserialize(report).ok()?;
    Some((parse_id(&report.id)?, report.how))
}

pub fn parse_id(id: &str) -> Option<u64> {
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(id, 16).ok().filter(|&id| id != 0)
}

pub fn in_reach(player: [f32; 3], door: [f32; 3]) -> bool {
    (player[0] - door[0]).powi(2) + (player[1] - door[1]).powi(2) + (player[2] - door[2]).powi(2)
        <= 9.0
}

#[derive(Default)]
pub struct ReportRate(VecDeque<(Instant, u64)>);

impl ReportRate {
    pub fn allow(&mut self, now: Instant, door: u64) -> bool {
        while self
            .0
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= Duration::from_secs(60))
        {
            self.0.pop_front();
        }
        if self.0.len() >= 10
            || self
                .0
                .iter()
                .rev()
                .take_while(|(at, _)| now.duration_since(*at) < Duration::from_secs(5))
                .any(|(_, id)| *id == door)
        {
            return false;
        }
        self.0.push_back((now, door));
        true
    }
}

#[test]
fn report_has_a_nonzero_door_and_a_known_kind() {
    use serde_json::json;
    assert_eq!(
        parse_report(&[json!({"id":"00000000000000AB", "how":"pick"})]),
        Some((0xab, BreachKind::Pick))
    );
    assert_eq!(
        parse_report(&[json!({"id":"00000000000000ab", "how":"unknown"})]),
        Some((0xab, BreachKind::Unknown))
    );
    assert!(Interact::PickAndBreach.allows(BreachKind::Unknown));
    assert!(!Interact::Pick.allows(BreachKind::Unknown));
    for args in [
        vec![json!({"id":"0000000000000000", "how":"pick"})],
        vec![json!({"id":"00000000000000ab", "how":"open"})],
        vec![json!({"id":"00000000000000ab", "how":"force", "pos":[0,0,0]})],
        vec![json!({"id":"00000000000000ab", "how":"force"}), json!(null)],
    ] {
        assert_eq!(parse_report(&args), None);
    }
}

#[test]
fn reach_counts_height_and_rate_counts_both_door_and_player() {
    let door = [2.0, 3.0, 4.0];
    assert!(in_reach([2.0, 3.0, 7.0], door));
    assert!(!in_reach([2.0, 3.0, 7.1], door));
    assert!(!in_reach([f32::NAN, 3.0, 4.0], door));
    let now = Instant::now();
    let mut rate = ReportRate::default();
    assert!(rate.allow(now, 1));
    assert!(!rate.allow(now + Duration::from_secs(4), 1));
    assert!(rate.allow(now + Duration::from_secs(5), 1));
    for id in 2..=9 {
        assert!(rate.allow(now + Duration::from_secs(5), id));
    }
    assert!(!rate.allow(now + Duration::from_secs(59), 10));
    assert!(rate.allow(now + Duration::from_secs(60), 10));
}
