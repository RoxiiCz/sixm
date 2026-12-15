use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Value, Variadic};
use serde_json::json;

use super::*;
use crate::to_json;

const MANIFEST_TEXT: &str = r#"
fx_version "cerulean"
game { 'gta5' }
lua54 'yes'
author 'someone'
version '1.2.3'
files {
    "ui/*.png",
    "ui/index.html"
}
ui_page "ui/index.html"
shared_script 'config.lua'
client_scripts { 'a.lua', 'b.lua' }
server_script { "s.lua" }
server_export "Lock"
exports { 'One', 'Two' }
my_data 'thing' { some = 'table' }
"#;

type Said = Rc<RefCell<Vec<(String, Vec<Json>)>>>;

/// A VM with FiveM's side on, its messages kept.
fn vm(server: bool, info: &Info) -> (Vm, Said) {
    let vm = Vm::new("radar", Limits { memory: 64 << 20, per_call: Duration::from_millis(500) }, |_| {}).unwrap();
    let said: Said = Default::default();
    let s = said.clone();
    if server {
        vm.function("net", "emit", move |lua, (to, name, args): (i64, String, Variadic<Value>)| {
            s.borrow_mut().push((format!("net {to} {name}"), to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.function("", "players", |lua, ()| to_lua(lua, &json!([{"id": 3, "name": "p"}]))).unwrap();
        vm.function("", "player", |lua, id: u32| to_lua(lua, &if id == 3 { json!({"id": 3, "name": "p", "key": "ab", "pos": {"x": 1, "y": 2, "z": 3}}) } else { Json::Null })).unwrap();
        vm.function("", "is_admin", |_, id: i64| Ok(id == 3)).unwrap();
        vm.function("", "kick", |_, _: Value| Ok(true)).unwrap();
        vm.set("SERVER", true).unwrap();
    } else {
        vm.function("net", "emit", move |lua, (name, args): (String, Variadic<Value>)| {
            s.borrow_mut().push((format!("net {name}"), to_json(lua, args)?));
            Ok(())
        })
        .unwrap();
        vm.function("", "me", |lua, ()| to_lua(lua, &json!({"id": 7, "name": "me"}))).unwrap();
        vm.function("", "players", |lua, ()| to_lua(lua, &json!([{"id": 7, "name": "me"}]))).unwrap();
        vm.function("", "player", |lua, id: u32| to_lua(lua, &if id == 7 { json!({"id": 7, "name": "me"}) } else { Json::Null })).unwrap();
        let s = said.clone();
        vm.function("ui", "notify", move |_, (text, _): (String, Value)| {
            s.borrow_mut().push(("notice".into(), vec![text.into()]));
            Ok(())
        })
        .unwrap();
        vm.function("input", "overlay_busy", |_, ()| Ok(false)).unwrap();
        vm.function("input", "has_key", |_, k: String| Ok(k == "f5")).unwrap();
        vm.function("input", "pressed", |lua, k: String| Ok(lua.named_registry_value::<Option<String>>("pressed")? == Some(k))).unwrap();
        vm.function("input", "down", |lua, k: String| Ok(lua.named_registry_value::<Option<String>>("pressed")? == Some(k))).unwrap();
        vm.set("CLIENT", true).unwrap();
    }
    let s = said.clone();
    vm.function("__fivem", "others", move |lua, (name, args): (String, Variadic<Value>)| {
        s.borrow_mut().push((format!("others {name}"), to_json(lua, args)?));
        Ok(())
    })
    .unwrap();
    vm.enable_fivem(info).unwrap();
    (vm, said)
}

fn run_for(vm: &Vm, ms: u64) -> Vec<String> {
    let (start, mut errors) = (Instant::now(), Vec::new());
    while start.elapsed() < Duration::from_millis(ms) {
        errors.extend(vm.fire("tick", &[]));
        errors.extend(vm.tick());
        std::thread::sleep(Duration::from_millis(1));
    }
    errors
}

#[test]
fn a_manifest_is_read_in_order() {
    let m = Manifest::read(MANIFEST_TEXT).unwrap();
    assert_eq!(m.one("fx_version"), Some("cerulean"));
    assert_eq!(m.one("ui_page"), Some("ui/index.html"));
    assert_eq!(m.list("file"), ["ui/*.png", "ui/index.html"]);
    assert_eq!(m.scripts("client"), ["config.lua", "a.lua", "b.lua"]);
    assert_eq!(m.scripts("server"), ["config.lua", "s.lua"]);
    assert_eq!(m.info("server").exports, ["Lock"]);
    assert_eq!(m.info("client").exports, ["One", "Two"]);
    assert!(Manifest::read("while true do end").unwrap_err().contains("took longer"));
    assert!(Manifest::read("this is not lua").is_err());
}

#[test]
fn file_patterns_stay_in_their_folder() {
    for (p, s, yes) in [
        ("ui/*.png", "ui/a.png", true),
        ("ui/*.png", "ui/sub/a.png", false),
        ("ui/**/*.png", "ui/sub/deep/a.png", true),
        ("ui/**/*.png", "ui/a.png", true),
        ("**/*.lua", "a.lua", true),
        ("*.lua", "x/a.lua", false),
        ("A.lua", "a.lua", true),
        ("**", "x/y", true),
    ] {
        assert_eq!(matches(p, s), yes, "{p} {s}");
    }
}

#[test]
fn remove_only_the_registered_listener() {
    let (vm, _) = vm(true, &Info::default());
    vm.load_fivem(
        "listeners.lua",
        r#"
        local seen = ""
        local function f() seen = seen .. "F" end
        local first = AddEventHandler("order", f)
        local middle = AddEventHandler("order", function() seen = seen .. "G" end)
        local last = RegisterNetEvent("order", f)
        local function check(expected)
            seen = ""
            TriggerEvent("order")
            assert(seen == expected)
        end
        check("FGF")
        RemoveEventHandler(last)
        check("FG")
        RemoveEventHandler(last)
        check("FG")
        RemoveEventHandler(first)
        check("G")
        RemoveEventHandler(middle)
        check("")
        "#,
    )
    .unwrap();
}

#[test]
fn cfx_words_become_luau_and_lines_stay() {
    assert_eq!(joaat("adder"), -1_216_765_807);
    let (out, _) = translate("local a <const> = `adder` -- `x`\nlocal s = 'a `b`' .. [[ `c`\n ]]\nif a <b then end");
    assert_eq!(out, "local a  = (-1216765807) -- `x`\nlocal s = 'a `b`' .. [[ `c`\n ]]\nif a <b then end");
}

#[test]
fn nested_events_keep_their_own_cancellation() {
    for server in [false, true] {
        let (vm, said) = vm(server, &Info::default());
        vm.load_fivem(
            "nested.lua",
            r#"
            AddEventHandler("inner", function(stop) if stop then CancelEvent() end end)
            AddEventHandler("outer", function(stop)
                if stop then CancelEvent() end
                inner_ok = TriggerEvent("inner", not stop)
                inner_stop = WasEventCanceled()
            end)
            for _, stop in ipairs({true, false}) do
                assert(TriggerEvent("outer", stop) == (not stop))
                assert(WasEventCanceled() == stop)
                assert(inner_ok == stop and inner_stop == (not stop))
            end
            AddEventHandler("later", function() Wait(0); CancelEvent(); resumed = true end)
            assert(TriggerEvent("later") and not WasEventCanceled())
            "#,
        )
        .unwrap();
        assert_eq!(said.borrow().len(), 5);
        assert!(run_for(&vm, 10).is_empty());
        assert_eq!(vm.eval("return resumed").unwrap(), json!(true));
        vm.load_fivem("clean.lua", "assert(TriggerEvent('clean') and not WasEventCanceled())").unwrap();
    }
}

#[test]
fn threads_wait_and_handlers_have_a_source() {
    let (vm, said) = vm(true, &Info::default());
    vm.load_fivem(
        "s.lua",
        r#"
        steps = {}
        Citizen.CreateThread(function() for i = 1, 3 do steps[#steps + 1] = i; Wait(5) end end)
        CreateThread(function() error("broken") end)
        RegisterNetEvent("hello")
        AddEventHandler("hello", function(pos, list)
            local _source = source
            Wait(1)
            TriggerClientEvent("back", _source, #(pos - vector3(1, 2, 0)), type(pos), list[4], list[1] == nil)
        end)
        RegisterCommand("w", function(source, args) TriggerClientEvent("cmd", source, GetPlayerName(source), args[1], GetEntityCoords(GetPlayerPed(source))) end)
        AddEventHandler("playerDropped", function(reason) TriggerEvent("gone", source, reason) end)
        "#,
    )
    .unwrap();
    assert!(vm.listens("hello") && !vm.listens("gone"));
    let quiet = vm.fire_net("hello", Some(3), &[json!({"x": 1, "y": 2, "z": 4}), json!([null, null, "x", 1])]);
    assert!(quiet.is_empty(), "{quiet:?}");
    vm.command("w", 3, &["one".into()], "w one").unwrap().unwrap();
    vm.fire("player_left", &[json!({"id": 3})]);
    let errors = run_for(&vm, 60);
    assert!(errors.len() == 1 && errors[0].contains("broken"), "{errors:?}");
    assert_eq!(vm.eval("return steps").unwrap(), json!([1, 2, 3]));
    let said = said.borrow();
    let find = |n: &str| said.iter().find(|(x, _)| x == n).map(|(_, a)| Json::from(a.clone())).unwrap_or_default();
    assert_eq!(find("net 3 back"), json!([4, "vector3", 1, true]));
    assert_eq!(find("net 3 cmd"), json!(["p", "one", {"x": 1, "y": 2, "z": 3}]));
    assert_eq!(find("others gone"), json!([3, "left"]));
}

#[test]
fn closed_kvp_searches_release_their_slots() {
    let vm = Vm::new("search", Limits { per_call: Duration::from_millis(500), ..Limits::CLIENT }, |_| {}).unwrap();
    vm.set("SERVER", true).unwrap();
    vm.function("__fivem", "kvp_keys", |_, ()| Ok(vec!["a1", "b1", "a2"])).unwrap();
    vm.enable_fivem(&Info::default()).unwrap();
    vm.load_fivem(
        "search.lua",
        r#"
        local a, b = StartFindKvp("a"), StartFindKvp("b")
        assert(FindKvp(a) == "a1")
        EndFindKvp(a)
        local c = StartFindKvp("a")
        EndFindKvp(a)
        assert(FindKvp(a) == nil and FindKvp(b) == "b1")
        assert(FindKvp(c) == "a1" and FindKvp(c) == "a2" and FindKvp(c) == nil)
        EndFindKvp(b)
        EndFindKvp(c)
        "#,
    )
    .unwrap();

    let scan = || {
        vm.load_fivem("repeat.lua", "for i = 1, 4096 do EndFindKvp(StartFindKvp('z')) end").unwrap();
        vm.lua().gc_collect().unwrap();
        vm.lua().used_memory()
    };
    let warm = scan();
    // Allow allocator noise, but not thousands of retained empty tables.
    assert!(scan() < warm + 64 * 1024);
}

#[test]
fn the_games_side_has_keys_notices_and_kept_values() {
    let dir = std::env::temp_dir().join(format!("sixm-fivem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("radar.json");
    let load = || {
        let (vm, said) = vm(false, &Info { meta: [("version".to_owned(), vec!["1.3".to_owned()])].into(), exports: vec!["Lock".into()] });
        // Kept values are the host's to give before the scripts: here after.
        (vm, said)
    };
    {
        let raw = Vm::new("radar", Limits::CLIENT, |_| {}).unwrap();
        raw.fivem_kvp(file.clone()).unwrap();
        raw.load("t", "__fivem.kvp_set('a', 'text'); __fivem.kvp_set('n', 3); __fivem.kvp_set('gone', 1); __fivem.kvp_set('gone', nil)").unwrap();
        let again = Vm::new("radar", Limits::CLIENT, |_| {}).unwrap();
        again.fivem_kvp(file.clone()).unwrap();
        assert_eq!(again.eval("return {__fivem.kvp_get('a'), __fivem.kvp_get('n'), #__fivem.kvp_keys()}").unwrap(), json!(["text", 3, 2]));
        assert!(again.load("t", "__fivem.kvp_set('big', string.rep('x', 2000000))").is_err());
        assert_eq!(again.eval("return #__fivem.kvp_keys()").unwrap(), json!(2));
    }
    let _ = std::fs::remove_dir_all(&dir);

    let (vm, said) = load();
    vm.load_fivem(
        "c.lua",
        r#"
        function Lock(a) return a + 1 end
        RegisterCommand("remote", function() TriggerServerEvent("pressed", GetPlayerServerId(PlayerId())) end)
        RegisterKeyMapping("remote", "Open", "keyboard", "F5")
        RegisterKeyMapping("remote2", "Open", "keyboard", "NOSUCH")
        SetNotificationTextEntry("STRING")
        AddTextComponentSubstringPlayerName("plate ~b~SET")
        DrawNotification(false, true)
        got = { GetResourceMetadata(GetCurrentResourceName(), "version"), exports.radar:Lock(4), tostring(vector2(1, 2).yx), #vector2(3, 4),
            json.encode({ vector3(1, 2, 3) }), json.decode("{no") == nil, ("x"):rep(2), type(_G.Lock) }
        TriggerEvent("chat:addMessage", { args = { "a", "b" } })
        "#,
    )
    .unwrap();
    assert_eq!(vm.eval("return got").unwrap(), json!(["1.3", 5, "vector2(2.000000, 1.000000)", 5, r#"[{"x":1,"y":2,"z":3}]"#, true, "xx", "function"]));
    assert!(run_for(&vm, 3).is_empty());
    vm.lua().set_named_registry_value("pressed", "f5").unwrap();
    vm.fire("tick", &[]);
    let said = said.borrow();
    assert!(said.contains(&("notice".into(), vec![json!("plate SET")])), "{said:?}");
    assert!(said.contains(&("net pressed".into(), vec![json!(7)])), "{said:?}");
    assert!(said.contains(&("others chat:add".into(), vec![json!({"kind": "system", "text": "a: b"})])), "{said:?}");
}

#[test]
fn what_is_missing_is_named() {
    let (vm, _) = vm(false, &Info::default());
    let src = r#"
        local function mine() end
        function mine.each(first, second) first(); second() end
        Other = function() end
        mine(); Other(); Wait(0)
        if (DoesNotExist(1)) then SetPedArmour(1, 2) end
        -- Commented(1)
        x.Field(1); y:Method(2)
    "#;
    assert_eq!(vm.fivem_missing([src].into_iter()), ["DoesNotExist", "SetPedArmour"]);
}

/// The check runs after the scripts, with no time limit: a resource's own
/// `__index` on its globals must not run in it. If it does, the thread spins
/// for the rest of the test run: it is left on purpose, as the timeout is the
/// only way to see a hang.
#[test]
fn what_is_missing_runs_none_of_the_scripts() {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (vm, _) = vm(false, &Info::default());
        let src = r#"
            local G = getmetatable(_G).__index
            setmetatable(_G, { __index = function(_, k) if k == "Zz" then while true do end end return G[k] end })
            if false then Zz() end
        "#;
        vm.load_fivem("a.lua", src).unwrap();
        let _ = done.send(vm.fivem_missing([src].into_iter()));
    });
    let missing = finished.recv_timeout(Duration::from_secs(10)).expect("the check ran the resource's own __index");
    assert_eq!(missing, ["Zz"]);
}

#[test]
fn a_caught_time_limit_gives_no_more_time() {
    let vm = Vm::new("r", Limits { memory: 8 << 20, per_call: Duration::from_millis(30) }, |_| {}).unwrap();
    let start = Instant::now();
    assert!(vm.load("t", "while true do pcall(function() while true do end end) end").is_err());
    assert!(start.elapsed() < Duration::from_secs(2));
}
