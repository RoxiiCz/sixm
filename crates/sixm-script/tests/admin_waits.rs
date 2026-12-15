//! Admins never wait between chat commands; players keep their waits.

use serde_json::{Value as Json, json};
use sixm_script::{Limits, Vm};

/// Player 1 is an admin, player 2 is not. `said` is every chat line and
/// notice as {to, text}; the clock only moves when a test moves it.
const FIXTURE: &str = r#"
    clock, said, kept = 0, {}, {}
    people = {
        {id=1, name="Admin", key="aaaaaaaaaaaa", zone=0, pos={x=0,y=0,z=0}},
        {id=2, name="Player", key="bbbbbbbbbbbb", zone=0, pos={x=1,y=0,z=0}},
    }
    function now() return clock end
    function players() return people end
    function player(id) return people[id] end
    function is_admin(id) return id == 0 or id == 1 end
    function notice(to, text) table.insert(said, {to, text}) end
    function net.emit(to, event, m)
        if event == "chat:add" then table.insert(said, {to, m.text}) end
    end
    function set_interval() end
    function set_timeout() end
    function spawn_car() return 10 end
    function remove_held_car() return true end
    function set_zone(id, zone) people[id].zone = zone; return true end
    store = {get = function(k) return kept[k] end, set = function(k, v) kept[k] = v end}
"#;

fn vm(name: &str, script: &str) -> Vm {
    let vm = Vm::new(name, Limits::SERVER, |_| {}).unwrap();
    vm.load("fixture", FIXTURE).unwrap();
    vm.load("server.luau", script).unwrap();
    vm
}

/// What player `id` has been told since last asked.
fn told(vm: &Vm, id: u32) -> Json {
    let lines = vm.eval(&format!(
        "local out, rest = {{}}, {{}}
        for _, m in said do
            if m[1] == {id} then table.insert(out, m[2]) else table.insert(rest, m) end
        end
        said = rest
        return out"
    ));
    // Nothing comes back as an empty object.
    match lines.unwrap() {
        Json::Object(o) if o.is_empty() => json!([]),
        lines => lines,
    }
}

fn waited(vm: &Vm, id: u32) -> bool {
    told(vm, id)
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t.as_str().unwrap().to_lowercase().contains("wait a moment"))
}

/// Runs `line` twice in a row for the admin, then for the player: whether
/// each was told to wait.
fn twice(vm: &Vm, line: &str) -> (bool, bool) {
    let mut words = line.split_whitespace();
    let command = words.next().unwrap();
    let args: Vec<String> = words.map(str::to_owned).collect();
    let mut waits = [false; 2];
    for (i, id) in [1, 2].into_iter().enumerate() {
        for _ in 0..2 {
            vm.command(command, id, &args, line).unwrap().unwrap();
        }
        waits[i] = waited(vm, id);
    }
    (waits[0], waits[1])
}

#[test]
fn car_bug_and_car_tools_wait_for_players_only() {
    let car = vm(
        "car",
        include_str!("../../../apps/sixm-server/resources/car/server.luau"),
    );
    assert_eq!(twice(&car, "car"), (false, true));
    let bug = vm(
        "bug",
        include_str!("../../../apps/sixm-server/resources/bug/server.luau"),
    );
    assert_eq!(twice(&bug, "bug the car sank"), (false, true));
    // Players may use car tools only where the host allows everyone.
    let tools = include_str!("../../../apps/sixm-server/resources/car-tools/server.luau");
    assert!(tools.contains(r#"local ACCESS = "admin""#));
    let tools = vm(
        "car-tools",
        &tools.replace(r#"local ACCESS = "admin""#, r#"local ACCESS = "all""#),
    );
    assert_eq!(twice(&tools, "fix"), (false, true));
}

#[test]
fn meet_invitations_wait_for_players_only() {
    let vm = vm(
        "waypoint",
        include_str!("../../../apps/sixm-server/resources/waypoint/server.luau"),
    );
    // Two seconds apart: past the one-second limit on the event itself.
    for id in [1, 2] {
        for at in [0, 2] {
            vm.load("time", &format!("clock = {at}")).unwrap();
            let args = [
                json!("share"),
                json!(0),
                json!(at + 1),
                json!(1),
                json!(2),
                json!(3),
            ];
            assert!(vm.fire_net("waypoint:ask", Some(id), &args).is_empty());
            assert!(vm.fire_net("waypoint:off", Some(id), &[]).is_empty());
        }
    }
    let admin = told(&vm, 1);
    assert_eq!(
        admin
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| *t == "Invitation sent. /meet off takes it back.")
            .count(),
        2,
        "{admin}"
    );
    assert_eq!(
        told(&vm, 2)[1],
        json!("Please wait a moment before inviting again.")
    );
}

#[test]
fn an_admin_changes_zone_without_waiting_and_chat_lines_keep_their_limit() {
    let vm = vm(
        "chat",
        include_str!("../../../apps/sixm-server/resources/chat/server.luau"),
    );
    // More than the five lines at once anyone may send.
    for n in 2..=8 {
        vm.command("zone", 1, &[n.to_string()], &format!("zone {n}"))
            .unwrap()
            .unwrap();
        assert_eq!(told(&vm, 1), json!([format!("you are in zone {n}")]));
    }
    for _ in 0..6 {
        vm.command("me", 2, &["waves".into()], "me waves")
            .unwrap()
            .unwrap();
    }
    assert!(waited(&vm, 2));
}
