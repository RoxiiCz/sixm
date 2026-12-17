use super::{Handle, Json, Target, Value, Vm};
use larp_net::doors::{self, BreachKind, Interact, LIMIT, ReportRate, Rule};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::{Rc, Weak},
    time::Instant,
};

#[derive(Clone, Copy, Default, PartialEq)]
struct InteractRule {
    mode: Option<Interact>,
    position: Option<[f32; 3]>,
}
#[derive(Default)]
pub(super) struct Doors {
    entries: BTreeMap<String, (Weak<()>, bool)>,
    dirty: bool,
    open_entries: BTreeMap<String, (Weak<()>, f32)>,
    open_dirty: bool,
    interact: BTreeMap<String, (Weak<()>, InteractRule)>,
    interact_dirty: bool,
    reports: BTreeMap<u32, ReportRate>,
}

fn key(id: Value) -> mlua::Result<String> {
    if let Value::String(s) = id {
        let s = s.to_str()?;
        if doors::parse_id(s.as_ref()).is_some() {
            return Ok(s.to_ascii_lowercase());
        }
    }
    Err(mlua::Error::runtime(
        "expected a nonzero door ID string of 16 hex digits",
    ))
}

fn ratio_arg(value: Value) -> mlua::Result<Option<f32>> {
    let raw = match value {
        Value::Nil => return Ok(None),
        Value::Integer(n) => n as f64,
        Value::Number(n) => n,
        _ => {
            return Err(mlua::Error::runtime(
                "expected a finite open ratio in -1..=1 or nil",
            ));
        }
    };
    if !raw.is_finite() || !(-1.0..=1.0).contains(&raw) {
        return Err(mlua::Error::runtime(
            "expected a finite open ratio in -1..=1 or nil",
        ));
    }
    Ok(Some(if raw == 0.0 { 0.0 } else { raw as f32 }))
}

impl Doors {
    fn prune(&mut self) {
        let n = self.entries.len();
        self.entries
            .retain(|_, (owner, _)| owner.strong_count() > 0);
        self.dirty |= self.entries.len() != n;
        let open_n = self.open_entries.len();
        self.open_entries
            .retain(|_, (owner, _)| owner.strong_count() > 0);
        self.open_dirty |= self.open_entries.len() != open_n;
        let interact_n = self.interact.len();
        self.interact
            .retain(|_, (owner, _)| owner.strong_count() > 0);
        self.interact_dirty |= self.interact.len() != interact_n;
    }

    fn check_owner(&self, id: &str, token: &Rc<()>) -> mlua::Result<()> {
        let mine = Rc::downgrade(token);
        if self
            .entries
            .get(id)
            .is_some_and(|(owner, _)| !owner.ptr_eq(&mine))
            || self
                .open_entries
                .get(id)
                .is_some_and(|(owner, _)| !owner.ptr_eq(&mine))
            || self
                .interact
                .get(id)
                .is_some_and(|(owner, _)| !owner.ptr_eq(&mine))
        {
            return Err(mlua::Error::runtime("another resource controls this door"));
        }
        Ok(())
    }

    fn set_interact(
        &mut self,
        id: String,
        token: &Rc<()>,
        change: impl FnOnce(&mut InteractRule),
    ) -> mlua::Result<()> {
        self.prune();
        self.check_owner(&id, token)?;
        let old = self
            .interact
            .get(&id)
            .map_or(InteractRule::default(), |entry| entry.1);
        let mut rule = old;
        change(&mut rule);
        if rule == old {
            return Ok(());
        }
        if rule == InteractRule::default() {
            self.interact.remove(&id);
        } else {
            if self.interact.len() >= LIMIT && !self.interact.contains_key(&id) {
                return Err(mlua::Error::runtime("door override limit reached"));
            }
            self.interact.insert(id, (Rc::downgrade(token), rule));
        }
        self.interact_dirty = true;
        Ok(())
    }

    pub(super) fn left(&mut self, player: u32) {
        self.reports.remove(&player);
    }

    pub(super) fn accept(
        &mut self,
        from: u32,
        door: u64,
        how: BreachKind,
        at: [f32; 3],
        now: Instant,
    ) -> bool {
        self.prune();
        let id = format!("{door:016x}");
        let Some((_, rule)) = self.interact.get(&id) else {
            return false;
        };
        if rule.mode.is_some_and(|mode| !mode.allows(how))
            || !rule
                .position
                .is_some_and(|position| doors::in_reach(at, position))
        {
            return false;
        }
        match self.entries.get(&id) {
            Some((_, false)) => return false,
            None if self.open_entries.contains_key(&id) => return false,
            _ => {}
        }
        self.reports.entry(from).or_default().allow(now, door)
    }

    pub(super) fn send(&mut self, h: &Handle, player: Option<u32>) {
        self.prune();
        if self.dirty || (player.is_some() && !self.entries.is_empty()) {
            let target = match player {
                Some(id) => Target::Player(id),
                None => {
                    self.dirty = false;
                    Target::All
                }
            };
            let rules = self
                .entries
                .iter()
                .map(|(id, (_, lock))| (id.clone(), Json::Bool(*lock)))
                .collect();
            h.emit_for_feature(
                target,
                larp_net::world::EMPTY_WORLD,
                "sixm:doors1",
                vec![Json::Object(rules)],
            );
        }
        if self.open_dirty || (player.is_some() && !self.open_entries.is_empty()) {
            let target = match player {
                Some(id) => Target::Player(id),
                None => {
                    self.open_dirty = false;
                    Target::All
                }
            };
            let rules = self
                .open_entries
                .iter()
                .filter_map(|(id, (_, ratio))| {
                    serde_json::Number::from_f64(f64::from(*ratio))
                        .map(|n| (id.clone(), Json::Number(n)))
                })
                .collect();
            h.emit_for_feature(
                target,
                larp_net::world::EMPTY_WORLD,
                "sixm:doors_open1",
                vec![Json::Object(rules)],
            );
        }
        if self.interact_dirty || (player.is_some() && !self.interact.is_empty()) {
            let target = match player {
                Some(id) => Target::Player(id),
                None => {
                    self.interact_dirty = false;
                    Target::All
                }
            };
            let rules = self
                .interact
                .iter()
                .map(|(id, (_, rule))| {
                    (
                        id.clone(),
                        serde_json::json!(Rule {
                            interact: rule.mode,
                            report: rule.position.is_some()
                        }),
                    )
                })
                .collect();
            h.emit_for_feature(
                target,
                larp_net::world::DOOR_BREACH,
                doors::SNAPSHOT,
                vec![Json::Object(rules)],
            );
        }
    }
}
pub(super) fn bind(vm: &Vm, doors: Rc<RefCell<Doors>>) -> Result<(), String> {
    // The VM retains the only strong references. Failed starts and reloads expire too.
    let token = Rc::new(());
    let state = doors.clone();
    let lock_token = token.clone();
    vm.function(
        "SixM",
        "SetDoorLocked",
        move |_, (id, value): (Value, Value)| {
            let id = key(id)?;
            let mut d = state.borrow_mut();
            d.prune();
            d.check_owner(&id, &lock_token)?;
            match value {
                Value::Nil => {
                    d.dirty |= d.entries.remove(&id).is_some();
                }
                Value::Boolean(lock) => {
                    if d.entries.get(&id).is_some_and(|(_, old)| *old == lock) {
                        return Ok(());
                    }
                    if d.entries.len() >= LIMIT && !d.entries.contains_key(&id) {
                        return Err(mlua::Error::runtime("door override limit reached"));
                    }
                    d.entries.insert(id, (Rc::downgrade(&lock_token), lock));
                    d.dirty = true;
                }
                _ => return Err(mlua::Error::runtime("expected true, false or nil")),
            }
            Ok(())
        },
    )?;
    let state = doors.clone();
    vm.function("SixM", "IsDoorLocked", move |_, id: Value| {
        let id = key(id)?;
        let mut d = state.borrow_mut();
        d.prune();
        Ok(d.entries.get(&id).is_some_and(|(_, lock)| *lock))
    })?;
    let state = doors.clone();
    let open_token = token.clone();
    vm.function(
        "SixM",
        "SetDoorOpen",
        move |_, (id, value): (Value, Value)| {
            let id = key(id)?;
            let ratio = ratio_arg(value)?;
            let mut d = state.borrow_mut();
            d.prune();
            d.check_owner(&id, &open_token)?;
            match ratio {
                None => {
                    d.open_dirty |= d.open_entries.remove(&id).is_some();
                }
                Some(ratio) => {
                    if d.open_entries.get(&id).is_some_and(|(_, old)| *old == ratio) {
                        return Ok(());
                    }
                    if d.open_entries.len() >= LIMIT && !d.open_entries.contains_key(&id) {
                        return Err(mlua::Error::runtime("door override limit reached"));
                    }
                    d.open_entries.insert(id, (Rc::downgrade(&open_token), ratio));
                    d.open_dirty = true;
                }
            }
            Ok(())
        },
    )?;
    let state = doors.clone();
    vm.function("SixM", "GetDoorOpen", move |_, id: Value| {
        let id = key(id)?;
        let mut d = state.borrow_mut();
        d.prune();
        Ok(d.open_entries.get(&id).map(|(_, ratio)| f64::from(*ratio)))
    })?;
    bind_interact(vm, doors, token)
}

fn bind_interact(
    vm: &Vm,
    doors: Rc<RefCell<Doors>>,
    token: Rc<()>,
) -> Result<(), String> {
    let setter = |when_true| {
        let state = doors.clone();
        let token = token.clone();
        move |_: &mlua::Lua, (id, value): (Value, Value)| {
            let id = key(id)?;
            let mode = match value {
                Value::Nil => None,
                Value::Boolean(false) => Some(Interact::Disabled),
                Value::Boolean(true) => Some(when_true),
                _ => return Err(mlua::Error::runtime("expected true, false or nil")),
            };
            state
                .borrow_mut()
                .set_interact(id, &token, |rule| rule.mode = mode)
        }
    };
    vm.function("SixM", "SetDoorPickable", setter(Interact::Pick))?;
    vm.function("SixM", "SetDoorBreachable", setter(Interact::PickAndBreach))?;
    let state = doors.clone();
    vm.function("SixM", "GetDoorInteract", move |_, id: Value| {
        let id = key(id)?;
        let mut d = state.borrow_mut();
        d.prune();
        Ok(d.interact
            .get(&id)
            .and_then(|(_, rule)| rule.mode.map(Interact::as_str)))
    })?;
    vm.function(
        "SixM",
        "SetDoorBreachPosition",
        move |_, (id, value): (Value, Value)| {
            let id = key(id)?;
            let position = match value {
                Value::Nil => None,
                Value::Table(t) => {
                    let read = |axis| -> mlua::Result<f32> {
                        match t.raw_get::<Value>(axis)? {
                            Value::Integer(n) if (-100_000..=100_000).contains(&n) => Ok(n as f32),
                            Value::Number(n) if (-100_000.0..=100_000.0).contains(&n) => {
                                Ok(n as f32)
                            }
                            _ => Err(mlua::Error::runtime(
                                "expected finite door coordinates x, y, z",
                            )),
                        }
                    };
                    Some([read("x")?, read("y")?, read("z")?])
                }
                _ => {
                    return Err(mlua::Error::runtime(
                        "expected a door position table or nil",
                    ));
                }
            };
            doors
                .borrow_mut()
                .set_interact(id, &token, |rule| rule.position = position)
        },
    )
}

#[test]
fn door_policy_lifetime() {
    let doors = Rc::new(RefCell::new(Doors::default()));
    let make = || {
        let vm = Vm::new("doors", sixm_script::Limits::SERVER, |_| {}).unwrap();
        bind(&vm, doors.clone()).unwrap();
        vm
    };
    let a = make();
    let b = make();
    let set = "SixM.SetDoorLocked('6812AB5A722AB8AD',true)";
    assert!(a.load("bad", "SixM.SetDoorLocked(42,true)").is_err());
    a.load("set", set).unwrap();
    b.load("read", "assert(SixM.IsDoorLocked('6812ab5a722ab8ad'))")
        .unwrap();
    assert!(b.load("conflict", set).is_err());
    drop(a);
    b.load(
        "released",
        "assert(not SixM.IsDoorLocked('6812ab5a722ab8ad'))",
    )
    .unwrap();
    b.load("set", set).unwrap();
    b.load("clear", "SixM.SetDoorLocked('6812ab5a722ab8ad',nil)")
        .unwrap();
    assert!(doors.borrow().entries.is_empty());
}

#[test]
fn door_interact_policy_lifetime() {
    let doors = Rc::new(RefCell::new(Doors::default()));
    let make = || {
        let vm = Vm::new("doors", sixm_script::Limits::SERVER, |_| {}).unwrap();
        bind(&vm, doors.clone()).unwrap();
        vm
    };
    let a = make();
    let b = make();
    let set = "SixM.SetDoorBreachable('6812AB5A722AB8AD', true)";
    assert!(
        a.load("bad", "SixM.SetDoorBreachable('6812ab5a722ab8ad', 'on')")
            .is_err()
    );
    assert!(
        a.load(
            "bad_pos",
            "SixM.SetDoorBreachPosition('6812ab5a722ab8ad', {x=0/0,y=0,z=0})"
        )
        .is_err()
    );
    a.load("both", set).unwrap();
    b.load(
        "read",
        "assert(SixM.GetDoorInteract('6812ab5a722ab8ad') == 'pick_and_breach')",
    )
    .unwrap();
    assert!(
        b.load("conflict", "SixM.SetDoorLocked('6812ab5a722ab8ad', true)")
            .is_err()
    );
    a.load("pick", "SixM.SetDoorPickable('6812ab5a722ab8ad', true)")
        .unwrap();
    a.load(
        "position",
        "SixM.SetDoorBreachPosition('6812ab5a722ab8ad', {x=1,y=2,z=3})",
    )
    .unwrap();
    b.load(
        "read",
        "assert(SixM.GetDoorInteract('6812ab5a722ab8ad') == 'pick')",
    )
    .unwrap();
    let id = 0x6812ab5a722ab8ad;
    let now = Instant::now();
    assert!(
        !doors
            .borrow_mut()
            .accept(1, id, BreachKind::Force, [1., 2., 3.], now)
    );
    assert!(
        !doors
            .borrow_mut()
            .accept(1, id, BreachKind::Pick, [1., 2., 7.], now)
    );
    assert!(
        doors
            .borrow_mut()
            .accept(1, id, BreachKind::Pick, [1., 2., 6.], now)
    );
    assert!(
        !doors
            .borrow_mut()
            .accept(1, id, BreachKind::Pick, [1., 2., 3.], now)
    );
    a.load(
        "disabled",
        "SixM.SetDoorBreachable('6812ab5a722ab8ad', false)",
    )
    .unwrap();
    assert!(
        !doors
            .borrow_mut()
            .accept(2, id, BreachKind::Pick, [1., 2., 3.], now)
    );
    a.load("default", "SixM.SetDoorPickable('6812ab5a722ab8ad', nil)")
        .unwrap();
    assert!(
        doors
            .borrow_mut()
            .accept(2, id, BreachKind::Force, [1., 2., 3.], now)
    );
    a.load("unlocked", "SixM.SetDoorLocked('6812ab5a722ab8ad', false)")
        .unwrap();
    assert!(
        !doors
            .borrow_mut()
            .accept(3, id, BreachKind::Force, [1., 2., 3.], now)
    );
    drop(a);
    assert!(
        !doors
            .borrow_mut()
            .accept(3, id, BreachKind::Force, [1., 2., 3.], now)
    );
    b.load("new_owner", set).unwrap();
    b.load("clear", "SixM.SetDoorPickable('6812ab5a722ab8ad', nil)")
        .unwrap();
    assert!(doors.borrow().interact.is_empty());
}

#[test]
fn door_open_policy_lifetime() {
    let doors = Rc::new(RefCell::new(Doors::default()));
    let make = || {
        let vm = Vm::new("doors", sixm_script::Limits::SERVER, |_| {}).unwrap();
        bind(&vm, doors.clone()).unwrap();
        vm
    };
    let a = make();
    let b = make();
    let set = "SixM.SetDoorOpen('6812AB5A722AB8AD', 1)";
    assert!(a.load("bad_id", "SixM.SetDoorOpen(42, 1)").is_err());
    assert!(a.load("bad_type", "SixM.SetDoorOpen('6812AB5A722AB8AD', true)").is_err());
    assert!(a.load("oob_hi", "SixM.SetDoorOpen('6812AB5A722AB8AD', 1.5)").is_err());
    assert!(a.load("oob_lo", "SixM.SetDoorOpen('6812AB5A722AB8AD', -1.5)").is_err());
    assert!(a.load("nan", "SixM.SetDoorOpen('6812AB5A722AB8AD', 0/0)").is_err());
    assert!(a.load("inf", "SixM.SetDoorOpen('6812AB5A722AB8AD', 1/0)").is_err());

    // Unset returns nil.
    a.load("nil_read", "assert(SixM.GetDoorOpen('6812ab5a722ab8ad') == nil)")
        .unwrap();
    a.load("set", set).unwrap();
    b.load("read", "assert(SixM.GetDoorOpen('6812ab5a722ab8ad') == 1)")
        .unwrap();
    // Same resource can also combine SetDoorLocked and SetDoorOpen on the same door.
    a.load("same_lock", "SixM.SetDoorLocked('6812ab5a722ab8ad', false)")
        .unwrap();
    // Another resource cannot take over either lock or open rules on that door.
    assert!(b.load("conflict_open", set).is_err());
    assert!(b.load("conflict_lock", "SixM.SetDoorLocked('6812ab5a722ab8ad', true)").is_err());
    // Negative zero normalizes to 0.0.
    a.load("neg_zero", "SixM.SetDoorOpen('6812ab5a722ab8ad', -0.0)")
        .unwrap();
    assert!(!doors.borrow().open_entries["6812ab5a722ab8ad"].1.is_sign_negative());
    drop(a);
    b.load(
        "released",
        "assert(SixM.GetDoorOpen('6812ab5a722ab8ad') == nil)",
    )
    .unwrap();
    b.load("set_neg", "SixM.SetDoorOpen('6812ab5a722ab8ad', -0.5)")
        .unwrap();
    b.load("read_neg", "assert(SixM.GetDoorOpen('6812ab5a722ab8ad') == -0.5)")
        .unwrap();
    b.load("clear", "SixM.SetDoorOpen('6812ab5a722ab8ad', nil)")
        .unwrap();
    assert!(doors.borrow().open_entries.is_empty());
}
