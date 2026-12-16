//! A player can have a valid body long after it stopped following. Keep the
//! clock by player, not by body, and do no native work under the puppet lock.
use super::*;

static REBUILD: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var("SIXM_REBUILD_FAR_BODY").as_deref() == Ok("1"));
const INTERVAL: Duration = Duration::from_millis(250);
const QUIET: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Watch {
    last: Option<Instant>,
    run: Option<(Guid, u64, Instant)>,
    reported: Option<Instant>,
}

impl Watch {
    pub(super) fn cooling(&self, now: Instant) -> bool {
        self.reported.is_some_and(|t| now.saturating_duration_since(t) < QUIET)
    }

    // Every missing or ambiguous sample starts the five seconds over.
    fn observe(&mut self, now: Instant, sample: Option<(Guid, u64, f32)>) -> bool {
        if self.last.replace(now).is_some_and(|t| now.saturating_duration_since(t) > INTERVAL * 2) {
            self.run = None;
        }
        let Some((g, model, error)) = sample.filter(|(_, _, e)| e.is_finite() && *e > 40.) else {
            self.run = None;
            return false;
        };
        let since = match self.run {
            Some((old, had, t)) if (old, had) == (g, model) => t,
            _ => now,
        };
        self.run = Some((g, model, since));
        if now.saturating_duration_since(since) <= Duration::from_secs(5) || self.cooling(now) {
            return false;
        }
        self.reported = Some(now); // same gate for a report and any replacement
        self.run = None;
        true
    }
}

fn on_foot(s: &PlayerState) -> bool {
    grounded_owner(s) && s.seat == larp_net::NO_SEAT
}

fn clear(p: &Puppet, ped: Guid, s: &PlayerState, newest: &PlayerState, seated: Option<bool>,
         handover: bool, task_block: Option<&str>) -> bool {
    matches!(p.ped, Slot::Have { guid, model } if guid == ped && model == s.model && model == newest.model)
        && p.player_spawn.received == Some(ped) && !p.player_spawn.ambiguous && p.player_spawn.mark.is_none()
        && p.pending_swap.is_none() && matches!(p.vehicle, Slot::None)
        && !handover && p.handback == Handback::Idle && p.riding.is_none() && p.boarding.is_none()
        && !p.seat_deferred && seated == Some(false) && on_foot(s) && on_foot(newest)
        && task_block.is_none() && !p.air.is_active() && !p.dead && p.died_at.is_none()
        && p.stale_knockdown.is_none() && p.hurt == 0 && p.impact.is_none()
}

// Called only after the regular step, so a successful snap is already visible.
// The caller has removed this player from by_player for this frame.
pub(super) fn check(m: &Mod, view: &View, id: u32, p: &Puppet, watch: &mut Watch, before: Option<Guid>,
                    here: Option<Vector3>, s: &PlayerState, newest: &PlayerState, received: Instant,
                    now: Instant) -> bool {
    let target = v3(newest.pos);
    let eligible = |g, model| {
        before == Some(g) && p.local_frame.is_some_and(|me| me != g)
            && model != 0 && model == newest.model && model == s.model
            && now.saturating_duration_since(received) <= INTERVAL
            && here.is_some_and(|at| at.distance(target) <= 100.)
            && !crate::tp::busy()
    };
    let (ped, model) = match p.ped {
        Slot::Have { guid, model } if eligible(guid, model) => (guid, model),
        _ => { watch.run = None; return false; }
    };
    if watch.cooling(now) || watch.last.is_some_and(|t| now.saturating_duration_since(t) < INTERVAL) {
        return false;
    }
    let sample = (|| {
        if retired(ped) || world::existence(m, ped) != Some(true)
            || world::model_of(m, ped) != Some(model) { return None; }
        Some((ped, model, game::coords(m, ped)?.distance(target)))
    })();
    if !watch.observe(now, sample) { return false; }
    let Some((_, _, error)) = sample else { return false };
    let block = world::task_block(m, ped);
    let seated = game::in_any_vehicle(m, ped);
    let handover = view.object_handoff.iter().any(|(key, at)| {
        now.saturating_duration_since(*at) <= Duration::from_secs(1)
            && view.objects.get(key).is_some_and(|o| o.owner == id)
    });
    let rebuild = *REBUILD && clear(p, ped, s, newest, seated, handover, block)
        && !reaction(p, ped) && !swing_owns_tasks(p, now) && crate::story::free(m)
        && !pending_ped_at(model, target) && game::player_ped(m) == p.local_frame
        && world::model_of(m, ped) == Some(model);
    let doing = p.doing.replace(' ', "_");
    let reason = block.unwrap_or("ready");
    let line = format!("ev=far_body id={id} error={error:.1} doing={doing} task={reason} rebuild={}", u8::from(rebuild));
    // stats coalesces identical event kinds in one second; keep the local detail.
    m.log(&line);
    crate::stats::event(line);
    rebuild
}

#[cfg(test)]
mod tests {
    use super::*;
    const PED: Guid = Guid { low: 11, high: 12 };

    #[test]
    fn only_continuous_error_counts_and_a_replacement_keeps_the_minute() {
        let start = Instant::now();
        let mut w = Watch::default();
        let mut sample = |n, g, e: Option<f32>| w.observe(start + INTERVAL * n, e.map(|d| (g, 7, d)));
        for reset in [Some(0.), Some(40.), None, Some(f32::NAN)] {
            // Healthy teleport, exact threshold, missing and invalid read.
            let mut run = Watch::default();
            for n in 0..=21 {
                let error = if n == 20 { reset } else { Some(80.) };
                assert!(!run.observe(start + INTERVAL * n, error.map(|d| (PED, 7, d))));
            }
        }
        for n in 0..=20 { assert!(!sample(n, PED, Some(41.))); }
        assert!(sample(21, PED, Some(41.)));
        let other = Guid { low: 8, high: 9 };
        for n in 22..261 { assert!(!sample(n, other, Some(41.))); }
        assert!(sample(261, other, Some(41.)));
        assert!(!sample(400, other, Some(41.)));
    }

    #[test]
    fn rebuild_requires_receipt_and_uncontested_grounded_body() {
        let mut p = Puppet::new();
        p.ped = Slot::Have { guid: PED, model: 7 };
        let s = PlayerState { model: 7, health: 100, ..Default::default() };
        let safe = |p: &Puppet| clear(p, PED, &s, &s, Some(false), false, None);
        assert!(!safe(&p));
        p.player_spawn.received = Some(PED);
        assert!(safe(&p));
        for seated in [None, Some(true)] {
            assert!(!clear(&p, PED, &s, &s, seated, false, None));
        }
        assert!(!clear(&p, PED, &s, &s, Some(false), true, None));
        assert!(!clear(&p, PED, &s, &s, Some(false), false, Some("falling")));
        for changed in [
            PlayerState { model: 8, ..s },
            PlayerState { flags: flags::IN_AIR, ..s },
            PlayerState { flags: flags::RAGDOLL, ..s },
            PlayerState { vehicle: 8, ..s },
            PlayerState { seat_parent: 3, ..s },
        ] {
            assert!(!clear(&p, PED, &s, &changed, Some(false), false, None));
            assert!(!clear(&p, PED, &changed, &s, Some(false), false, None));
        }
        p.handback = Handback::Pending;
        assert!(!safe(&p));
        p.handback = Handback::Idle;
        p.ped = Slot::Asked { model: 7, at: Vector3::default(), before: None, since: Instant::now() };
        assert!(!safe(&p));
    }
}
