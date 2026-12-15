use serde_json::json;
use sixm_script::{Limits, Vm};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const SCRIPT: &str = include_str!("../../../apps/sixm-server/resources/moderation/server.luau");

#[test]
fn announcement_policy() {
    let vm = Vm::new("moderation", Limits::SERVER, |_| {}).unwrap();
    let granted = Rc::new(Cell::new(false));
    let role = granted.clone();
    vm.function("", "is_admin", move |_, id: u32| Ok(id == 0 || (id == 7 && role.get()))).unwrap();
    vm.function("", "notice", |_, _: (u32, String)| Ok(())).unwrap();
    let sent = Rc::new(RefCell::new(Vec::<String>::new()));
    let lines = sent.clone();
    vm.function("net", "emit", move |_, (to, event, line): (i64, String, mlua::Table)| {
        assert_eq!((to, event.as_str()), (-1, "chat:add"));
        assert_eq!(line.raw_get::<String>("kind")?, "server");
        lines.borrow_mut().push(line.raw_get("text")?);
        Ok(())
    })
    .unwrap();
    vm.load("server.luau", SCRIPT).unwrap();
    assert!(vm.command_info("announce").unwrap().restricted);
    let send = |id, text: &str| {
        let args: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        vm.command("announce", id, &args, &format!("announce {text}")).unwrap().unwrap();
    };
    send(7, "not granted");
    granted.set(true);
    send(7, "");
    send(7, "bad\u{7}control");
    send(7, &"é".repeat(161));
    assert!(sent.borrow().is_empty());
    // An admin never waits between notices.
    send(7, "first notice");
    send(7, "right after");
    send(0, "console");
    assert_eq!(
        &*sent.borrow(),
        &[
            "An admin: first notice",
            "An admin: right after",
            "An admin: console"
        ]
    );
    send(7, &"é".repeat(160));
    assert_eq!(sent.borrow().len(), 4);
    granted.set(false);
    send(7, "revoked");
    assert_eq!(sent.borrow().len(), 4);
}

#[test]
fn moderation_checks_source_and_input() {
    let vm = Vm::new("moderation", Limits::SERVER, |_| {}).unwrap();
    vm.function("", "is_admin", |_, id: u32| Ok(id == 0 || id == 7)).unwrap();
    vm.function("", "notice", |_, _: (u32, String)| Ok(())).unwrap();
    vm.function("", "now", |_, ()| Ok(1)).unwrap();
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    vm.function("", "moderate", move |_, (src, kind, id, text): (u32, String, u32, String)| {
        let expected = if seen.get() < 2 { (7,"kick",3,"test") } else { (3,"acceptbring",7,"42") };
        assert_eq!((src, kind.as_str(), id, text.as_str()), expected);
        seen.set(seen.get() + 1);
        Ok("OK")
    }).unwrap();
    vm.load("server.luau", SCRIPT).unwrap();
    assert!(vm.command_info("kick").unwrap().restricted);
    for (id, target) in [(9, "#3"), (7, "3"), (7, "#0"), (7, "#3"), (7, "#3")] {
        vm.command("kick", id, &[target.into(), "test".into()], "kick").unwrap().unwrap();
    }
    assert_eq!(calls.get(), 2); // The admin's second kick runs at once.
    for cmd in ["bring","goto"] {
        assert!(vm.command_info(cmd).unwrap().restricted);
        vm.command(cmd,3,&["#7".into()],cmd).unwrap().unwrap();
    }
    assert!(!vm.command_info("acceptbring").unwrap().restricted);
    for src in [0,3,3] {
        vm.command("acceptbring",src,&["#7".into(),"42".into()],"acceptbring").unwrap().unwrap();
    }
    assert_eq!(calls.get(),3); // A player's second acceptbring, at once, waits.
}

/// The moderation script with `fixture` first: six players (1 and 6 are
/// admins; 5 is in another zone), what they're told and who is moved.
fn movers(script: &str) -> Vm {
    let vm = Vm::new("moderation", Limits::SERVER, |_| {}).unwrap();
    vm.load(
        "fixture",
        r#"
        clock, said, moved = 0, {}, {}
        people = {
            {id=1, name="Boss", zone=0, pos={x=0,y=0,z=0}},
            {id=2, name="Andy", zone=0, pos={x=50,y=0,z=0}},
            {id=3, name="Andrea", zone=0, pos={x=5,y=0,z=0}},
            {id=4, name="Tide", zone=0, pos={x=900,y=0,z=0}},
            {id=5, name="Racer", zone=3, pos={x=1,y=0,z=0}},
            {id=6, name="Other Admin", zone=0, pos={x=2,y=0,z=0}},
        }
        function now() return clock end
        function players() return people end
        function player(id) for _, p in people do if p.id == id then return p end end return nil end
        function is_admin(id) return id == 0 or id == 1 or id == 6 end
        function notice(_, text) table.insert(said, text) end
        function set_timeout(ms, fn) assert(ms == 500); step = fn end
        function step_move_group(enabled)
            assert(enabled)
            pulses = (pulses or 0) + 1
            return pulses < 2
        end
        function moderate(_, action, id, to)
            if action == "tp_group" then
                table.insert(moved, "group>" .. id)
                return "Group move queued; arrival is not confirmed."
            end
            assert(action == "tp")
            table.insert(moved, id .. ">" .. to)
            return if id == 3 then "Request not sent." else "Move request sent. Arrival is not confirmed."
        end
    "#,
    )
    .unwrap();
    vm.load("server.luau", script).unwrap();
    vm
}

/// `/move` (what `/tp <who> <to>` runs) from `src`: what they were told, and
/// who was moved where.
fn moving(vm: &Vm, src: u32, line: &str) -> (String, String) {
    vm.load("later", "clock += 2; said, moved = {}, {}")
        .unwrap();
    let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    vm.command("move", src, &args, &format!("move {line}"))
        .unwrap()
        .unwrap();
    let said = vm.eval("return said[#said] or ''").unwrap();
    let moved = vm.eval("return table.concat(moved, ',')").unwrap();
    (
        said.as_str().unwrap().to_owned(),
        moved.as_str().unwrap().to_owned(),
    )
}

#[test]
fn move_requires_an_explicit_source_and_destination() {
    let vm = movers(SCRIPT);
    assert!(vm.command_info("move").unwrap().restricted);
    let m = |src, line| moving(&vm, src, line);
    assert_eq!(m(2, "#2 @s").0, "Only an admin can move other players.");
    assert!(m(1, "Andy @s").1.is_empty());
    assert!(m(1, "#4 Andy").1.is_empty());
    assert_eq!(m(1, "#2 @s"), ("Move request sent. Arrival is not confirmed.".into(), "2>1".into()));
    assert_eq!(m(1, "#3 @s").0, "Request not sent.");
    assert_eq!(m(1, "#2 @p").1, "2>1");
    assert!(m(1, "@p #2").0.contains("selects you"));
    assert!(m(1, "@s #2").1.is_empty());
    assert!(m(1, "#2 @a").1.is_empty());
    assert!(m(1, "#5 @s").1.is_empty());
    // At the same moment as the last: an admin doesn't wait.
    vm.load("same time", "clock -= 2").unwrap();
    assert_eq!(m(1, "#2 @s").1, "2>1");
    let off = movers(&SCRIPT.replace(r#"local moves = "admin""#, r#"local moves = "off""#));
    assert_eq!(moving(&off, 1, "#2 @s").0, "This server has turned off moving other players.");
}

#[test]
fn group_command_queues_one_operation_and_advances_on_timer() {
    let vm = movers(SCRIPT);
    assert_eq!(moving(&vm, 1, "@a @s"),
        ("Group move queued; arrival is not confirmed.".into(), "group>1".into()));
    vm.load("advance", "local first = step; step = nil; first(); assert(step); local last = step; step = nil; last(); assert(step == nil)").unwrap();
}

#[test]
fn admins_never_wait_between_commands_but_players_do() {
    let vm = movers(SCRIPT);
    let run = |command: &str, src: u32, line: &str| {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        vm.command(command, src, &args, &format!("{command} {line}"))
            .unwrap()
            .unwrap();
    };
    let said = || {
        vm.eval("local s = table.concat(said, '|'); said = {}; return s")
            .unwrap()
    };
    // The same move twice in a row, at the same moment: both go.
    run("move", 1, "#2 @s");
    run("move", 1, "#2 @s");
    assert_eq!(
        vm.eval("return table.concat(moved, ',')").unwrap(),
        json!("2>1,2>1")
    );
    let sent = "Move request sent. Arrival is not confirmed.";
    assert_eq!(said(), json!(format!("{sent}|{sent}")));
    // Accepting an invitation: an admin twice at once, a player waits.
    vm.load(
        "accepting",
        "function moderate(src) table.insert(said, 'accepted ' .. src); return '' end",
    )
    .unwrap();
    run("acceptbring", 6, "#1 42");
    run("acceptbring", 6, "#1 42");
    assert_eq!(said(), json!("accepted 6|accepted 6"));
    run("acceptbring", 2, "#1 42");
    run("acceptbring", 2, "#1 42");
    assert_eq!(
        said(),
        json!("accepted 2|Please wait a moment before trying again.")
    );
    vm.load("later", "clock += 1").unwrap();
    run("acceptbring", 2, "#1 42");
    assert_eq!(said(), json!("accepted 2"));
}
