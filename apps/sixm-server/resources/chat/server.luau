--!strict
-- The chat's server side: every line goes through here, and this decides
-- who hears it. Players' games show what `chat:add` sends them.
--
-- From players:  net event `chat:message` (text), and the commands below.
-- To players:    `chat:add` {kind, author, author_id, color, text, to, to_name}
--                (kind: say, near, me, whisper, server, system),
--                `chat:suggestions` {{name, help, usage, details}, ...} at
--                join: an admin's include the admins' own commands.

local MAX_LENGTH = 200 -- characters a line may have
local NEAR = 40 -- metres a /l line carries
local BURST, EVERY = 5, 1.5 -- lines at once, then one more every this many seconds

local COLOURS = {
	{ 120, 190, 255 },
	{ 255, 170, 90 },
	{ 140, 220, 140 },
	{ 240, 130, 200 },
	{ 250, 220, 110 },
	{ 150, 160, 255 },
	{ 110, 220, 210 },
	{ 230, 140, 120 },
}

local function colour(id: number)
	return COLOURS[(id % #COLOURS) + 1]
end

-- What a player may still send: {left, at}.
local allowance: { [number]: { left: number, at: number } } = {}
-- Whom each player last whispered with, for /r.
local last_whisper: { [number]: number } = {}

local function allowed(id: number): boolean
	if id == 0 then
		return true
	end
	local a = allowance[id] or { left = BURST, at = now() }
	a.left = math.min(BURST, a.left + (now() - a.at) / EVERY)
	a.at = now()
	allowance[id] = a
	if a.left < 1 then
		return false
	end
	a.left -= 1
	return true
end

-- A line as passed on: no control characters, spaces trimmed, at most
-- MAX_LENGTH characters (not bytes).
local function clean(text: any): string?
	if type(text) ~= "string" then
		return nil
	end
	text = text:gsub("%c", ""):match("^%s*(.-)%s*$")
	local ok, length = pcall(utf8.len, text)
	if not ok or length == nil then
		return nil -- not UTF-8
	end
	if length > MAX_LENGTH then
		text = text:sub(1, utf8.offset(text, MAX_LENGTH + 1) - 1)
	end
	if text == "" then
		return nil
	end
	return text
end

local function author(id: number)
	if id == 0 then
		return "server", { 250, 200, 90 }
	end
	local p = player(id)
	return p and p.name or ("#" .. id), colour(id)
end

local function line(kind: string, from: number, text: string, extra: { [string]: any }?)
	local name, c = author(from)
	local m = { kind = kind, author = name, author_id = from, color = c, text = text }
	for k, v in extra or {} do
		m[k] = v
	end
	return m
end

local function system(to: number, text: string)
	net.emit(to, "chat:add", { kind = "system", text = text })
end

-- Says a line from `from` to everyone (`kind` say or me).
local function to_all(kind: string, from: number, text: string?)
	local t = clean(text)
	if not t then
		return
	end
	if not allowed(from) then
		return system(from, "you are sending messages too fast: wait a moment")
	end
	print(kind == "me" and ("* " .. author(from) .. " " .. t) or (author(from) .. ": " .. t))
	net.emit(-1, "chat:add", line(kind, from, t))
end

net.on("chat:message", function(src: number, text: any)
	to_all("say", src, text)
end)

-- A player by "#id", id, name or the start of a name.
local function find(who: string): (number?, string?)
	if who:match("^#%d+$") then
		local id = tonumber(who:sub(2))
		if id and player(id) then return id end
		-- Never fall through to a display name if a selected player left.
		return nil, "they are not here"
	end
	local id = tonumber(who)
	if id and player(id) then
		return id
	end
	local low, exact, starts = who:lower(), {}, {}
	for _, p in players() do
		if p.name:lower() == low then
			table.insert(exact, p.id)
		elseif p.name:lower():sub(1, #low) == low then
			table.insert(starts, p.id)
		end
	end
	if #exact == 1 then
		return exact[1]
	elseif #exact == 0 and #starts == 1 then
		return starts[1]
	elseif #exact + #starts == 0 then
		return nil, "no player `" .. who .. "`"
	end
	return nil, "`" .. who .. "` could be several players: use #id"
end

local function whisper(src: number, to: number, text: string?)
	local t = clean(text)
	if not t then
		return
	end
	if to == src then
		return system(src, "whispering to yourself?")
	end
	if not allowed(src) then
		return system(src, "you are sending messages too fast: wait a moment")
	end
	local target = player(to)
	if not target then
		return system(src, "they are not here")
	end
	last_whisper[src], last_whisper[to] = to, src
	-- Whispers are not logged: they are between the two.
	local m = line("whisper", src, t, { to = to, to_name = target.name })
	net.emit(to, "chat:add", m)
	if src ~= 0 then
		net.emit(src, "chat:add", m)
	end
end

register_command("me", function(src, args, raw)
	to_all("me", src, raw:match("^%S+%s+(.*)$"))
end, { help = "an action: /me waves", usage = "/me <action>", details = { "action: what you do, shown as your name and it, e.g. /me waves" } })

local function near(src, args, raw)
	local t = clean(raw:match("^%S+%s+(.*)$"))
	if not t then
		return
	end
	if not allowed(src) then
		return system(src, "you are sending messages too fast: wait a moment")
	end
	local me = player(src)
	local heard = 0
	for _, p in players() do
		local close = p.id == src
		if not close and me and me.pos and p.pos and p.zone == me.zone then
			local dx, dy, dz = p.pos.x - me.pos.x, p.pos.y - me.pos.y, p.pos.z - me.pos.z
			close = math.sqrt(dx * dx + dy * dy + dz * dz) <= NEAR
		end
		if close then
			if p.id ~= src then
				heard += 1
			end
			net.emit(p.id, "chat:add", line("near", src, t))
		end
	end
	print(author(src) .. " (near, " .. heard .. " heard): " .. t)
end
local NEAR_HELP = { usage = "/l <text>", details = { "text: what you say, heard by players within " .. NEAR .. " m" } }
register_command("l", near, { help = "to those within " .. NEAR .. " m: /l hello", usage = NEAR_HELP.usage, details = NEAR_HELP.details })
register_command("near", near, { help = "as /l", usage = "/near <text>", details = NEAR_HELP.details })

local function whisper_command(src, args, raw)
	local who, text = raw:match("^%S+%s+(%S+)%s+(.*)$")
	if not who then
		return system(src, "/w <player> <text>")
	end
	local to, problem = find(who)
	if not to then
		return system(src, problem or "no such player")
	end
	whisper(src, to, text)
end
local WHISPER = { "who: the start of a player's name or their #id; Tab inserts #id", "text: what only they see" }
register_command("w", whisper_command, { help = "to one player: /w <name or #id> <text>", usage = "/w <who> <text>", details = WHISPER })
register_command("whisper", whisper_command, { help = "as /w", usage = "/whisper <who> <text>", details = WHISPER })
register_command("msg", whisper_command, { help = "as /w", usage = "/msg <who> <text>", details = WHISPER })

register_command("r", function(src, args, raw)
	local to = last_whisper[src]
	if not to then
		return system(src, "no one has whispered with you yet")
	end
	whisper(src, to, raw:match("^%S+%s+(.*)$"))
end, { help = "answers the last whisper: /r <text>", usage = "/r <text>", details = { "text: sent to whoever last whispered to you" } })

register_command("say", function(src, args, raw)
	local t = clean(raw:match("^%S+%s+(.*)$"))
	if t then
		print("server: " .. t)
		net.emit(-1, "chat:add", line("server", 0, t))
	end
end, { help = "the server speaks: /say <text>", restricted = true, usage = "/say <text>", details = { "text: shown to everyone as from the server" } })

register_command("players", function(src)
	local names = {}
	for _, p in players() do
		table.insert(names, "#" .. p.id .. " " .. p.name .. (p.zone ~= 0 and (" (zone " .. p.zone .. ")") or ""))
	end
	system(src, #names .. " in: " .. table.concat(names, ", "))
end, { help = "who is in", usage = "/players", details = { "no values: everyone in, with their #id and zone" } })

-- Story players and free roam are kept apart: a game says which it is when
-- it connects, story players go to STORY_ZONE and only they are in it.
local STORY_ZONE = 1
local SCENE_ZONE = 1000
local story: { [number]: boolean } = {}

-- After a chat restart the server still knows each player's zone.
local function in_story(id: number, zone: number): boolean
	if story[id] ~= nil then
		return story[id]
	end
	return zone == STORY_ZONE or zone == SCENE_ZONE + id
end

-- A game that connects again while the server still holds its place says
-- its mode, then whether a cutscene is on. Nothing is said about one that
-- ended while it was away, so a held scene zone is kept only this long
-- without word of the cutscene. A cutscene itself is never timed.
local SCENE_WORD_MS = 10000
local waits: { [number]: number } = {}

local function stop_waiting(id: number)
	if waits[id] then
		clear_timer(waits[id])
		waits[id] = nil
	end
end

local function wait_for_scene(id: number)
	local timer
	timer = set_timeout(SCENE_WORD_MS, function()
		if waits[id] ~= timer then
			return
		end
		waits[id] = nil
		local now = player(id)
		if now and story[id] and now.zone == SCENE_ZONE + id then
			set_zone(id, STORY_ZONE)
		end
	end)
	waits[id] = timer
end

net.on("sixm:mode", function(src: number, on: any)
	local me = player(src)
	if not me then
		return
	end
	story[src] = on == true
	stop_waiting(src)
	-- Only change chat's own zones.
	if story[src] and me.zone == SCENE_ZONE + src then
		wait_for_scene(src)
	elseif story[src] and me.zone == 0 then
		set_zone(src, STORY_ZONE)
		system(src, "story mode: you are with the other story players (zone " .. STORY_ZONE .. ")")
	elseif not story[src] and (me.zone == STORY_ZONE or me.zone == SCENE_ZONE + src) then
		set_zone(src, 0)
		system(src, "you are back in free roam")
	end
end)

net.on("sixm:scene", function(src: number, on: any)
	local me = player(src)
	if not me or not in_story(src, me.zone) then
		return
	end
	stop_waiting(src)
	if on == true and me.zone == STORY_ZONE then
		set_zone(src, SCENE_ZONE + src)
	elseif on ~= true and me.zone == SCENE_ZONE + src then
		set_zone(src, STORY_ZONE)
	end
end)

register_command("zone", function(src, args)
	local function reply(text: string)
		if src == 0 then print(text) else system(src, text) end
	end
	local target, value = src, args[1]
	if value and (value:sub(1, 1) == "#" or args[2]) then
		local digits = value:match("^#(%d+)$")
		local id = digits and tonumber(digits)
		if not id or id < 1 or id > 4294967295 then
			return reply("use a player number: /zone #id <number>")
		end
		target, value = id, args[2]
	end
	if target == 0 or args[3] or (args[1] and not value) then
		return reply("usage: /zone #id <number>")
	end
	local me = player(target)
	if not me then
		return reply("no player #" .. target)
	end
	if not value then
		return reply("you are in zone " .. me.zone .. ": /zone [#id] <number>")
	end
	local n = value:match("^%d+$") and tonumber(value)
	if not n or n % 1 ~= 0 or n < 0 or n > 999 then
		return reply("zones are 0 to 999")
	end
	-- After a restart, a race or other private resource zone conceals
	-- the player's mode. Don't guess free roam and split them from story.
	if story[target] == nil and me.zone >= SCENE_ZONE and me.zone ~= SCENE_ZONE + target then
		return reply("mode unknown: leave the race or private zone first")
	end
	local is_story = in_story(target, me.zone)
	if is_story and n ~= STORY_ZONE then
		return reply("story mode stays in zone " .. STORY_ZONE .. ": `story off` in F9 and restart for free roam")
	end
	if not is_story and n == STORY_ZONE then
		return reply("zone " .. STORY_ZONE .. " is for story mode: `story on` in F9 and restart")
	end
	if not set_zone(target, n) then
		return reply("could not move #" .. target)
	end
	if target ~= src then reply("#" .. target .. " is in zone " .. n) end
	system(target, "you are in zone " .. n)
end, { help = "a separate copy of the world: /zone [#id] <0-999>", restricted = true, usage = "/zone [#id] [0-999]",
	details = { "nothing: the zone you are in", "0-999: the zone to go to; 0 is the main world", "#id: move that player instead, e.g. /zone #5 0" } })

-- The commands player `id` may type, for the chat box's suggestions, Tab
-- and /help: an admin's include the admins' own (/time, /weather, /kick...).
local function suggestions(id: number): { any }
	local admin = is_admin(id)
	local out = {}
	for _, c in commands() do
		if not c.restricted or admin then
			table.insert(out, { name = c.name, help = c.help, usage = c.usage, details = c.details, complete = c.complete })
		end
	end
	return out
end

-- Whether each player was an admin when they were last sent the list:
-- `admin add` in the console doesn't restart this, so it is checked again.
local told_admin: { [number]: boolean } = {}
local function suggest(id: number)
	told_admin[id] = is_admin(id)
	net.emit(id, "chat:suggestions", suggestions(id))
end
set_interval(2000, function()
	for _, p in players() do
		if told_admin[p.id] ~= nil and told_admin[p.id] ~= is_admin(p.id) then suggest(p.id) end
	end
end)

on("player_joined", function(p)
	-- A lost connection taken over: its game has yet to say its mode.
	stop_waiting(p.id)
	suggest(p.id)
	net.emit(-1, "chat:add", { kind = "system", text = p.name .. " joined" })
end)

on("player_left", function(p)
	allowance[p.id] = nil
	story[p.id] = nil
	stop_waiting(p.id)
	last_whisper[p.id] = nil
	told_admin[p.id] = nil
	net.emit(-1, "chat:add", { kind = "system", text = p.name .. " left" })
end)

-- Started (or restarted) with players in: they get the suggestions again.
on("resource_started", function()
	for _, p in players() do
		suggest(p.id)
	end
end)
