use super::*;
use crate::{objects, puppets, ui};
use larp_net::{ObjectKind, View};

#[derive(Clone, Copy, PartialEq)]
struct Driver(Guid, Guid, u64, Option<(u32, u32)>);

fn driver(m: &Mod, v: &View) -> Option<Driver> {
    let id = v.id?;
    if crate::story::must_switch(m, false) || crate::tp::pending() || crate::combat::dead() { return None; }
    let me = game::player_ped(m)?;
    let car = world::vehicle_of(m, me)?;
    let model = world::model_of(m, car).filter(|n| *n != 0)?;
    let bound = objects::object_id_for_vehicle(car);
    if !alive(m, me) || !alive(m, car) || world::seat_occupant(m, car, -1) != Some(Some(me))
        || crate::ride::is_remotely_driven(m, v, car, bound)
        || with(|c| c.get(&car).is_some_and(|c| c.broken & EXPLODED != 0)) { return None; }
    if m.call(n::IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(car))?.bool()
        && !m.call(n::DOES_ENTITY_BELONG_TO_THIS_SCRIPT, &Args::new().guid(car).bool(false))?.bool() { return None; }
    let grant = if let Some(key) = bound {
        let o = v.objects.get(&key)?;
        if o.owner != id || o.kind != ObjectKind::Vehicle || o.model != model
            || !objects::grant_ready(o, car)
            || v.object_states.get(&key).is_some_and(|(s, _)| wrecked(s)) { return None; }
        Some((key, o.owner_epoch))
    } else {
        if !objects::private_car(v, car) || crate::npcs::is_shared(car)
            || puppets::possible_copy(car, model, game::coords(m, car)?) { return None; }
        None
    };
    Some(Driver(me, car, model, grant))
}

pub(crate) struct Pending(Driver, Instant);

pub(crate) fn tick(m: &Mod, v: &View, action: Option<String>, pending: &mut Option<Pending>) {
    if let Some(Pending(who, start)) = pending.take() {
        if start.elapsed() > Duration::from_secs(1) || driver(m, v) != Some(who) {
            ui::notify(m, "Couldn't confirm the repair.", 4000);
        } else if body(m, who.1) == Some(1.0) {
            ui::notify(m, "Car body repaired.", 4000);
        } else {
            *pending = Some(Pending(who, start));
        }
    }
    if let Some(action) = action && pending.is_none() {
        match run(m, v, &action) {
            Ok(Some(p)) => *pending = Some(p),
            Ok(None) => ui::notify(m, "Car turned upright.", 4000),
            Err(message) => ui::notify(m, message, 4000),
        }
    }
}

fn run(m: &Mod, v: &View, action: &str) -> Result<Option<Pending>, &'static str> {
    let unavailable = "Stop in the driver's seat of your own car in free roam.";
    let who = driver(m, v).ok_or(unavailable)?;
    let car = who.1;
    let stop = "Stop the car first.";
    let still = || float(m, n::GET_ENTITY_SPEED, car).is_some_and(|s| (0.0..=0.5).contains(&s));
    if !still() { return Err(stop); }
    if action == "flip" {
        let at = game::coords(m, car).filter(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
            .ok_or(unavailable)?;
        for id in v.players.keys().filter(|id| Some(**id) != v.id) {
            if v.states.get(id).is_some_and(|(s, _)| {
                let [x, y, z] = s.pos;
                (x - at.x).hypot(y - at.y).hypot(z - at.z) <= 3.0
            }) || puppets::ped_of(*id).and_then(|p| game::coords(m, p)).is_some_and(|p| p.distance(at) <= 3.0) {
                return Err("Another player is too close. Give them room first.");
            }
        }
        if !world::rotation(m, car).is_some_and(|r| r.y.is_finite() && r.y.abs() > 60.) {
            return Err("The car needs to be on its side or roof.");
        }
        if driver(m, v) != Some(who) || !still() { return Err(unavailable); }
        return if world::on_ground(m, car) { Ok(None) } else { Err("Couldn't turn the car upright.") };
    }
    let start = Instant::now();
    if action != "fix" || driver(m, v) != Some(who) || !still() || !fixed(m, car) {
        return Err("Couldn't repair the car.");
    }
    let p = parts(m, car);
    let read = body(m, car);
    with(|cars| {
        let c = cars.entry(car).or_default();
        c.parts = Some((start, p));
        (c.broken, c.body, c.wanted, c.whole) = (p, read, None, None);
    });
    Ok(Some(Pending(who, start)))
}

#[test]
fn access_and_cooldown_are_server_side() {
    let source = include_str!("../../../../apps/sixm-server/resources/car-tools/server.luau");
    // Uses after the first moment, then five seconds on: admin 1 never
    // waits, player 2 does.
    for (role, first, later) in [
        ("admin", 2, 3),
        ("all", 3, 5),
        ("off", 0, 0),
        ("typo", 0, 0),
    ] {
        let lua = mlua::Lua::new();
        lua.load(r#"
            cmd = {}
            function register_command(name, fn) cmd[name] = fn end
            function is_admin(id) return id == 1 end
            function player(id) return true end
            function on() end
            t, uses = 0, 0
            function now() return t end
            net = {on=on, emit=function(id, event) if event == "car-tools:use" then uses += 1 end end}
        "#).exec().unwrap();
        lua.load(source.replacen("\"admin\"", &format!("\"{role}\""), 1)).exec().unwrap();
        lua.load("cmd.fix(0); cmd.fix(1); cmd.flip(1); cmd.fix(2); cmd.flip(2)")
            .exec()
            .unwrap();
        assert_eq!(lua.globals().get::<i32>("uses").unwrap(), first);
        lua.load("t = 5; cmd.flip(1); cmd.flip(2)").exec().unwrap();
        assert_eq!(lua.globals().get::<i32>("uses").unwrap(), later);
    }
}
