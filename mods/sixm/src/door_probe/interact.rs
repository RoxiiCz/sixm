//! Apply policy to streamed records. Check the native's layer after calling it.
//! The measured flag write is the fallback when the native does not take it.
use super::{OVERRIDE, pool, read};
use larp_mod_api::{Args, Guid, Mod};
use larp_net::Client;
use larp_net::doors::{self, BreachKind, Interact, ReportRate, Rule};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const PICK: u32 = 0x1000;
const FORCE: u32 = 0x0fc2;
const MASK: u32 = PICK | FORCE;
const SAMPLE_AGE: Duration = Duration::from_millis(1250);

fn bits(mode: Interact) -> u32 {
    match mode {
        Interact::Disabled => 0,
        Interact::Pick => PICK,
        Interact::PickAndBreach => MASK,
    }
}

fn decode(args: &[Value]) -> Option<BTreeMap<u64, Rule>> {
    let [Value::Object(map)] = args else {
        return None;
    };
    if map.len() > doors::LIMIT {
        return None;
    }
    let mut rules = BTreeMap::new();
    for (id, value) in map {
        if rules
            .insert(doors::parse_id(id)?, Rule::deserialize(value).ok()?)
            .is_some()
        {
            return None;
        }
    }
    Some(rules)
}

#[derive(Clone, Copy)]
enum Change {
    Native,
    Direct { original: u32 },
}

#[derive(Clone, Copy)]
struct Held {
    handle: u32,
    bits: u32,
    change: Change,
}

#[derive(Clone, Copy)]
pub(super) struct Record {
    pub(super) handle: u32,
    pub(super) flags: u32,
    layers: u32,
    own_select: u32,
    own_value: u32,
}

impl Record {
    pub(super) fn from_bytes(base: usize, id: u64, data: &[u8; 0xa8]) -> Option<Self> {
        if data[..8] != (base + 0x633f2b0).to_le_bytes() || data[16..24] != id.to_le_bytes() {
            return None;
        }
        let word = |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
        Some(Self {
            handle: word(0x2c),
            flags: word(0x34),
            layers: (7..=12).fold(0, |mask, layer| mask | word(0x40 + layer * 8)),
            own_select: word(0x78),
            own_value: word(0x7c),
        })
    }

    fn current(base: usize, id: u64, door: usize, handle: u32) -> Option<Self> {
        Self::from_bytes(base, id, &read(door)?).filter(|r| r.handle == handle)
    }
}

fn native(m: &Mod, id: u64, select: u32, value: u32, release: u32) -> bool {
    m.call(
        OVERRIDE,
        &Args::new()
            .u64(id)
            .int(0)
            .uint(select)
            .uint(value)
            .uint(release),
    )
    .is_some()
}

fn restore_flags(flags: u32, original: u32, applied: u32, claimed: u32) -> u32 {
    let ours = MASK & (original ^ applied) & !(flags ^ applied) & !claimed;
    (flags & !ours) | (original & ours)
}

#[derive(Clone, Copy)]
struct Sample {
    handle: u32,
    flags: u32,
    at: Instant,
}

fn fell(old: Sample, new: Sample) -> bool {
    old.handle == new.handle
        && new.at.duration_since(old.at) <= SAMPLE_AGE
        && old.flags & 1 != 0
        && new.flags & 1 == 0
}

fn breach_kind(old_flags: u32, tool: Option<i32>) -> Option<BreachKind> {
    if old_flags & PICK == 0 {
        return None;
    }
    // The lock bit falls the same way for both. With a Snap Gun at a door
    // that also offers forcing, the game's record does not tell them apart.
    let forcible = old_flags & FORCE == FORCE;
    match (tool?, forcible) {
        (n, true) if n > 0 => Some(BreachKind::Unknown),
        (n, false) if n > 0 => Some(BreachKind::Pick),
        (_, true) => Some(BreachKind::Force),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Rules {
    rules: BTreeMap<u64, Rule>,
    held: BTreeMap<u64, Held>,
    nearby: BTreeMap<u64, Sample>,
    player: Option<Guid>,
    rate: ReportRate,
}

impl Rules {
    pub(super) fn snapshot(&mut self, m: &Mod, args: &[Value]) {
        let Some(rules) = decode(args) else {
            m.log("doors: invalid interaction policy snapshot");
            return;
        };
        self.nearby
            .retain(|id, _| rules.get(id) == self.rules.get(id));
        self.rules = rules;
    }

    /// No rule to apply and no override to release.
    pub(super) fn idle(&self) -> bool {
        self.rules.is_empty() && self.held.is_empty()
    }

    pub(super) fn tracks_reports(&self) -> bool {
        self.rules.values().any(|rule| rule.report)
    }

    pub(super) fn watch_player(&mut self, ped: Option<Guid>, now: Instant) {
        if self.player != ped {
            self.nearby.clear();
            self.player = ped;
        }
        self.nearby
            .retain(|_, sample| now.duration_since(sample.at) <= SAMPLE_AGE);
    }

    pub(super) fn reports(&self, id: u64) -> bool {
        self.rules.get(&id).is_some_and(|rule| rule.report)
    }

    pub(super) fn observe(
        &mut self,
        m: &Mod,
        client: &Client,
        id: u64,
        record: Record,
        nearby: bool,
        now: Instant,
    ) {
        let old = self.nearby.remove(&id);
        if !nearby {
            return;
        }
        let new = Sample {
            handle: record.handle,
            flags: record.flags,
            at: now,
        };
        self.nearby.insert(id, new);
        if let Some(old) = old
            && fell(old, new)
            && let Some(ped) = self.player
            && let Some(how) = breach_kind(
                old.flags,
                crate::inventory::count(m, ped, crate::inventory::SNAP_GUN),
            )
            && self.rules[&id].interact.is_none_or(|mode| mode.allows(how))
            && self.rate.allow(now, id)
        {
            client.emit(
                doors::BREACH,
                vec![json!({"id": format!("{id:016x}"), "how": how})],
            );
        }
    }

    pub(super) fn pending(&self, id: u64) -> bool {
        self.held.contains_key(&id)
            || self
                .rules
                .get(&id)
                .is_some_and(|rule| rule.interact.is_some())
    }

    pub(super) fn has_held(&self) -> bool {
        !self.held.is_empty()
    }

    pub(super) fn forget_unseen(&mut self, seen: &BTreeSet<u64>) {
        self.held.retain(|id, _| seen.contains(id));
        self.nearby.retain(|id, _| seen.contains(id));
    }

    /// Returns true if this scan tried to change a record or its override.
    pub(super) fn apply(
        &mut self,
        m: &Mod,
        base: usize,
        id: u64,
        door: usize,
        record: Record,
        loaded: impl FnOnce() -> bool,
    ) -> bool {
        let desired = self.rules.get(&id).and_then(|rule| rule.interact).map(bits);
        if self
            .held
            .get(&id)
            .is_some_and(|held| held.handle != record.handle)
        {
            self.held.remove(&id);
        }
        if let Some(held) = self.held.get(&id).copied() {
            if desired != Some(held.bits) {
                return self.release(m, base, id, door, record);
            }
            if record.flags & MASK == held.bits || record.layers & MASK != 0 {
                return false;
            }
            if let Change::Direct { .. } = held.change {
                return loaded() && write_flags(base, id, door, record, held.bits);
            }
            self.held.remove(&id);
        }
        let Some(want) = desired else { return false };
        if record.flags & MASK == want || record.layers & MASK != 0 || !loaded() {
            return false;
        }
        native(m, id, MASK, want, 0);
        let Some(after) = Record::current(base, id, door, record.handle) else {
            return true;
        };
        let taken = after.own_select & MASK;
        if taken == MASK && after.own_value & MASK == want && after.flags & MASK == want {
            self.held.insert(
                id,
                Held {
                    handle: record.handle,
                    bits: want,
                    change: Change::Native,
                },
            );
            return true;
        }
        if taken != 0 {
            native(m, id, 0, 0, taken);
        }
        if let Some(after) = Record::current(base, id, door, record.handle)
            && after.layers & MASK == 0
            && write_flags(base, id, door, after, want)
        {
            self.held.insert(
                id,
                Held {
                    handle: after.handle,
                    bits: want,
                    change: Change::Direct {
                        original: after.flags & MASK,
                    },
                },
            );
        }
        true
    }

    pub(super) fn release(
        &mut self,
        m: &Mod,
        base: usize,
        id: u64,
        door: usize,
        record: Record,
    ) -> bool {
        let Some(held) = self.held.get(&id).copied() else {
            return false;
        };
        let Some(fresh) =
            Record::current(base, id, door, held.handle).filter(|r| r.handle == record.handle)
        else {
            self.held.remove(&id);
            return false;
        };
        let released = match held.change {
            Change::Native => {
                let ours = fresh.own_select & MASK & !(fresh.own_value ^ held.bits);
                ours == 0 || native(m, id, 0, 0, ours)
            }
            Change::Direct { original } => {
                let restored = restore_flags(fresh.flags, original, held.bits, fresh.layers);
                restored == fresh.flags
                    || pool::replace_heap_word(door + 0x34, fresh.flags, restored)
            }
        };
        if released {
            self.held.remove(&id);
        }
        true
    }
}

fn write_flags(base: usize, id: u64, door: usize, record: Record, want: u32) -> bool {
    Record::current(base, id, door, record.handle).is_some_and(|r| {
        r.layers & MASK == 0
            && pool::replace_heap_word(door + 0x34, r.flags, (r.flags & !MASK) | want)
    })
}

#[test]
fn door_interaction_policy_bits_and_restoration() {
    assert_eq!(bits(Interact::Disabled), 0);
    assert_eq!(bits(Interact::Pick), 0x1000);
    assert_eq!(bits(Interact::PickAndBreach), 0x1fc2);
    assert_eq!(restore_flags(0x01000000 | PICK, MASK, PICK, 0), 0x0100_1fc2);
    assert_eq!(
        restore_flags(0x01000001 | PICK, MASK, PICK, 0x40),
        0x0100_1f83
    );
    assert_eq!(restore_flags(0x01000001 | FORCE, 0, MASK, 0), 0x0100_0001);
}

#[test]
fn interaction_snapshot_rejects_bad_ids_modes_and_duplicates() {
    let valid = json!({"interact":"pick", "report":true});
    assert_eq!(
        decode(&[json!({"00000000000000ab":valid})]).unwrap()[&0xab].interact,
        Some(Interact::Pick)
    );
    assert!(decode(&[json!({"00000000000000ab":valid,"00000000000000AB":valid})]).is_none());
    assert!(decode(&[json!({"0000000000000000":valid})]).is_none());
    assert!(decode(&[json!({"00000000000000ab":{"interact": "force", "report":true}})]).is_none());
}

#[test]
fn a_breach_needs_a_recent_falling_bit_on_the_same_record() {
    let at = Instant::now();
    let old = Sample {
        handle: 10,
        flags: 1 | MASK,
        at,
    };
    let new = Sample { flags: MASK, ..old };
    assert!(fell(old, new));
    assert!(!fell(old, Sample { handle: 11, ..new }));
    assert!(!fell(
        old,
        Sample {
            at: at + Duration::from_secs(2),
            ..new
        }
    ));
    assert!(!fell(new, new));
    assert_eq!(breach_kind(old.flags, Some(1)), Some(BreachKind::Unknown));
    assert_eq!(breach_kind(1 | PICK, Some(1)), Some(BreachKind::Pick));
    assert_eq!(breach_kind(old.flags, Some(0)), Some(BreachKind::Force));
    assert_eq!(breach_kind(1 | PICK, Some(0)), None);
    assert_eq!(breach_kind(1 | MASK, None), None);
}
