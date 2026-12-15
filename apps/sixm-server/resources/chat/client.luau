local function action(id: string, key: string, pad: string?): boolean
    if type(input.action_pressed) == "function" then return input.action_pressed(id) end
    return input.pressed(key) or (pad ~= nil and type(input.pad_pressed) == "function" and input.pad_pressed(pad))
end

--!strict
-- The chat box, in every player's game. The server's script decides who
-- hears what; this shows what it sends (`chat:add`) and sends what is typed.
--
-- T opens it (/ opens it with a / typed), Enter sends and closes, Esc
-- closes, Up/Down go through what was sent, Page Up/Down scroll, Tab
-- completes a command's name, a player's name or /help's. Closed, new
-- lines show for FADE seconds. Text goes to the server as `chat:message`;
-- a line starting with / runs a command (execute): this resource's own
-- (/clear, /help), else the server's (/me, /l, /w, /r, /players...).
-- With Settings > Players > Show player IDs in chat, names show their
-- player's ID (`Ann #5: hello`), on lines already there too.

local COLUMNS = 64
local KEEP = 200 -- lines kept to scroll back through
local ROWS_OPEN, ROWS_CLOSED = 12, 6
local FADE = 12 -- seconds a new line stays while the box is closed
local MAX_INPUT = 200
local RECALL = 50

-- `with_id`: the text with the player's ID by their name, where it has one.
type Piece = { text: string, color: any, with_id: string? }
type Line = { at: number, pieces: { Piece } }

local lines: { Line } = {}
local open = false
local typing = "" -- the line being typed
local sent: { string } = {}
local recall: number? = nil -- where Up/Down are in `sent`
local draft = "" -- the line being typed before Up
local scroll = 0 -- rows scrolled back from the newest
type Command = { name: string, help: string, usage: string?, details: { string }?, complete: { { string } }? }
local suggestions: { Command } = {}
-- Tab's completion: what was typed before the first Tab, and how many since.
local tab_base: string? = nil
local tab_step = 0
local shown = false
local web = false
local serial = 0
local last_web = ""
local next_web = 0
local function ready()
    return type(IsNuiReady) == "function" and IsNuiReady()
end

local function push(pieces: { Piece })
    serial += 1
	table.insert(lines, { at = now(), pieces = pieces })
	while #lines > KEEP do
		table.remove(lines, 1)
	end
end

local function system(text: string, color: any?)
	push({ { text = text, color = color or "dim" } })
end

-- Whether names show their player's ID (the settings). Asked each time the
-- box is drawn, so a change shows at once; a game that can't say has none.
local function show_ids(): boolean
	return type(chat) == "table" and type(chat.show_ids) == "function" and chat.show_ids() == true
end

-- `name` with player `id`'s ID by it, as "Ann #5"; nil if `id` is no player's.
local function tagged(name: string, id: any): string?
	if type(id) ~= "number" or id < 1 or id % 1 ~= 0 or name == "#" .. id then
		return nil
	end
	return name .. " #" .. id
end

-- A piece showing `name` (player `id`'s) between `before` and `after`.
local function named(before: string, name: string, id: any, after: string, color: any): Piece
	local tag = tagged(name, id)
	return { text = before .. name .. after, color = color, with_id = tag and (before .. tag .. after) }
end

-- A line's pieces as shown: with IDs by names when `ids`.
local function as_shown(pieces: { Piece }, ids: boolean): { Piece }
	local out = {}
	for _, p in pieces do
		table.insert(out, { text = if ids and p.with_id then p.with_id else p.text, color = p.color })
	end
	return out
end

local function add(m)
	if type(m) ~= "table" or type(m.text) ~= "string" then
		return
	end
	local who = tostring(m.author or "?")
	local c = m.color or "accent"
	local kind = m.kind
	if kind == "say" then
		push({ named("", who, m.author_id, ": ", c), { text = m.text, color = "text" } })
	elseif kind == "near" then
		push({ { text = "(near) ", color = "dim" }, named("", who, m.author_id, ": ", c), { text = m.text, color = "text" } })
	elseif kind == "me" then
		push({ named("* ", who, m.author_id, " " .. m.text, c) })
	elseif kind == "whisper" then
		local mine = me()
		if mine and m.author_id == mine.id then
			push({ named("(to ", tostring(m.to_name or "?"), m.to, ") " .. m.text, "accent") })
		else
			push({ named("(from ", who, m.author_id, ") " .. m.text, "accent") })
		end
	elseif kind == "server" then
		push({ { text = "server: " .. m.text, color = "warn" } })
	else
		system(m.text)
	end
end
net.on("chat:add", add)
-- A line only this player sees, from another resource's script here.
on("chat:add", add)

net.on("chat:suggestions", function(list)
	if type(list) == "table" then
		suggestions = list
        serial += 1
	end
end)

on("server_notice", function(text)
	system("server: " .. tostring(text), "warn")
end)

-- sixm's own /tp, for a server whose resources don't have one.
local OWN: { Command } = {
	{ name = "tp", help = "go to a player: /tp <name or #id>", usage = "/tp <name or #id>",
		details = { "name: the start of a player's name, e.g. /tp An; Tab inserts #id", "#id: a player's number, from /players" } },
}

-- Every command that can be typed here: this game's resources' own, the
-- server's, then sixm's; each name once, in order.
local function known(): { Command }
	local out, seen = {}, {}
	local function take(c)
		if type(c) == "table" and type(c.name) == "string" and c.name ~= "" and not seen[c.name] then
			seen[c.name] = true
			table.insert(out, c)
		end
	end
	if type(commands) == "function" then
		local ok, list = pcall(commands)
		if ok and type(list) == "table" then
			for _, c in list do take(c) end
		end
	end
	for _, c in suggestions do take(c) end
	for _, c in OWN do take(c) end
	table.sort(out, function(a, b) return a.name < b.name end)
	return out
end

-- The commands whose first value is a player: show names but insert IDs.
local NAMED = { tp = true, w = true, whisper = true, msg = true, move = true }

-- What Tab gives for `text` (as typed before the first Tab) after `step`
-- more Tabs, and every match. Unchanged when nothing matches.
local function complete(text: string, step: number): (string, { string })
	local matches = {}
	local tokens: { [string]: string } = {}
	local function pick(prefix: string, after: string): (string, { string })
		if #matches == 0 then return text, matches end
		table.sort(matches, function(a, b)
			-- A literal player name like "@a" comes before the group selector.
			if (tokens[a] == nil) ~= (tokens[b] == nil) then return tokens[a] ~= nil end
			return string.lower(a) < string.lower(b)
		end)
		local label = matches[step % #matches + 1]
		return prefix .. (tokens[label] or label) .. after, matches
	end
	-- A command's name.
	local word = text:match("^/(%S*)$")
	if word then
		for _, c in known() do
			if c.name:sub(1, #word) == string.lower(word) then table.insert(matches, c.name) end
		end
		return pick("/", " ")
	end
	-- /help's command.
	local asked = text:match("^/help%s+/?(%S*)$")
	if asked then
		for _, c in known() do
			if c.name:sub(1, #asked) == string.lower(asked) then table.insert(matches, c.name) end
		end
		return pick("/help ", "")
	end
	-- A value the command lists words for (as /weather's names).
	local name, rest = text:match("^/(%S+)%s+(.*)$")
	if not name then return text, matches end
	do
		local head, last = rest:match("^(.*%s)(%S*)$")
		head, last = head or "", last or rest
		local at = 1
		for _ in head:gmatch("%S+") do at += 1 end
		local words: { string }? = nil
		for _, c in known() do
			if c.name == string.lower(name) and type(c.complete) == "table" and type(c.complete[at]) == "table" then
				words = c.complete[at]
			end
		end
		if words and #words > 0 then
			local start = string.lower(last)
			for _, w in words do
				if type(w) == "string" and string.lower(w):sub(1, #start) == start then table.insert(matches, w) end
			end
			if #matches > 0 or not NAMED[string.lower(name)] then
				return pick(text:sub(1, #text - #last), " ")
			end
		end
	end
	-- A completed player is always one token, even for names like "Al Bo",
	-- "#5" or "@a". Never revisit a whisper once its message has started.
	local cmd = name:lower()
	if not NAMED[cmd] then return text, matches end
	local travel = cmd == "tp" or cmd == "move"
	local admin = false
	if travel then
		for _, c in known() do
			if c.name == "move" then admin = true end
		end
	end
	local before, part = "", rest
	if travel then
		local first, tail = rest:match("^(%S+)%s+(.*)$")
		if first and (first:match("^#%d+$") or first:lower():match("^@[pras]$")) then
			if not admin or first:lower() == "@s" then return text, matches end
			before, part = first .. " ", tail
		end
	elseif rest:find("%s") then
		return text, matches
	end
	local prefix = text:sub(1, #text - #rest) .. before
	local start = string.lower(part)
	if travel and start:sub(1, 1) == "@" then
		local selectors = { "@p", "@r" }
		if before ~= "" then table.insert(selectors, "@s")
		elseif admin then table.insert(selectors, "@a") end
		for _, s in selectors do
			if s:sub(1, #start) == start then table.insert(matches, s) end
		end
	end
	local mine = me()
	if type(players) == "function" then
		for _, p in players() do
			if type(p) == "table" and type(p.name) == "string" and type(p.id) == "number"
				and (not mine or p.id ~= mine.id) and string.lower(p.name):sub(1, #start) == start then
				local token = "#" .. p.id
				local label = p.name .. " (" .. token .. ")"
				tokens[label] = token
				table.insert(matches, label)
			end
		end
	end
	return pick(prefix, " ")
end

register_command("clear", function()
	lines = {}
    serial += 1
end, { help = "empties the chat box", usage = "/clear", details = { "no values: empties the chat box" } })

register_command("help", function(_, args)
	local asked = args and args[1]
	if asked then
		local name = string.lower((asked:gsub("^/", "")))
		for _, c in known() do
			if c.name == name then
				system(if type(c.usage) == "string" and c.usage ~= "" then c.usage else "/" .. c.name, "value")
				if c.help ~= "" then system("  " .. c.help) end
				if type(c.details) == "table" then
					for _, line in c.details do
						if type(line) == "string" then system("  " .. line) end
					end
				end
				return
			end
		end
		return system("No command /" .. name .. ". /help lists them.", "warn")
	end
	system("Chat defaults to T. See Settings > Controls.")
	system("Enter: send | Esc: close | Tab: complete | Up/Down: what you sent | PgUp/PgDn: scroll")
	system("/help <command> explains one and its values. Tab completes commands and names.")
	for _, s in known() do
		system("/" .. s.name .. (s.help ~= "" and ("  " .. s.help) or ""))
	end
end, { help = "the chat's keys and commands; /help <command> explains one",
	usage = "/help [command]",
	details = { "nothing: the keys, and every command you can use", "command: how to type it and what its values mean, e.g. /help tp" } })

-- The pieces of a line laid out in rows of `width` characters, breaking at
-- spaces where it can; rows after the first indented by two. Each row is a
-- list of spans {column, text, color}.
local function rows(pieces: { Piece }, width: number): { { any } }
	local cells = {}
	for _, p in pieces do
		for _, code in utf8.codes(p.text) do
			table.insert(cells, { ch = utf8.char(code), color = p.color })
		end
	end
	local out = {}
	local at, first = 1, true
	while at <= #cells or first do
		local indent = if first then 0 else 2
		local room = math.max(1, width - indent)
		local stop = math.min(at + room - 1, #cells)
		if stop < #cells then
			for i = stop, at + math.floor(room / 3), -1 do
				if cells[i].ch == " " then
					stop = i
					break
				end
			end
		end
		local spans = {}
		local last = nil
		for i = at, stop do
			local c = cells[i]
			if last and last[3] == c.color then
				last[2] ..= c.ch
			else
				last = { indent + (i - at), c.ch, c.color }
				table.insert(spans, last)
			end
		end
		table.insert(out, spans)
		at = stop + 1
		while at <= #cells and cells[at].ch == " " do
			at += 1
		end
		first = false
	end
	return out
end

local native_draft: string? = nil
local web_edit, web_open = 0, 0
local resume_web = false
local fenced = false
local function overlay(): boolean
    return type(IsTitleOverlayOpen) == "function" and IsTitleOverlayOpen()
end

local function open_box(with: string, force_native: boolean?)
    if overlay() then return end
    if native_draft ~= nil then
        with = native_draft
        native_draft = nil
        force_native = true
    end
	open = true
	tab_base, tab_step = nil, 0
	typing = with
	recall = nil
	scroll = 0
    last_web = ""
    next_web = 0
    if not force_native and ready() then
        SetNuiFocusKeepInput(false)
        web = SetNuiFocus(true, true) == true
        if web then
            web_open += 1
            if not resume_web then web_edit += 1 end
            resume_web = false
            return
        end
    end
	input.capture(true)
	input.text(true)
	local _ = input.typed() -- what was typed before it opened is not for the box
end

local function close_box()
    if web then SetNuiFocus(false, false) end
    web = false
    last_web = ""
    next_web = 0
	open = false
	tab_base, tab_step = nil, 0
	typing = ""
	recall = nil
	scroll = 0
	input.text(false)
	input.capture(false)
end

local function suspend_box()
    if open then
        if web then
            -- The page owns unsubmitted text. Resume that edit, never its old callbacks.
            resume_web = true
            fenced = true
        else native_draft = typing end
        close_box()
    end
    if shown then ui.hide("left"); shown = false end
end

-- The last character of `s` off (UTF-8).
local function drop_last(s: string): string
	if s == "" then
		return s
	end
	local last = utf8.offset(s, -1)
	return if last then s:sub(1, last - 1) else ""
end

local function send(line: string)
	line = line:match("^%s*(.-)%s*$") or ""
	if line == "" then
		return
	end
	if sent[#sent] ~= line then
		table.insert(sent, line)
		if #sent > RECALL then
			table.remove(sent, 1)
		end
	end
	if line:sub(1, 1) == "/" then
		execute(line:sub(2))
	else
		net.emit("chat:message", line)
	end
end

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("server-chat", function(data, cb)
        -- Callbacks run before the resource tick; do not replay a queued submit.
        if overlay() then suspend_box(); cb({ok=false,error="Map or menu is open."}); return end
        if not open or not web or type(data) ~= "table" then cb({ok=false,error="Chat is not open."}); return end
        if (data.session ~= nil or fenced) and data.session ~= web_open then
            cb({ok=false,error="That chat box has closed."}); return
        end
        if data.action == "close" then
            cb({ok=true})
            close_box()
            return
        end
        if data.action == "complete" then
            -- Tab in the page: what the line becomes, and every match.
            local text, step = data.text, data.step
            if type(text) ~= "string" or #text > MAX_INPUT*4 or type(step) ~= "number" or step < 0 or step > 1000 then
                cb({ok=false,error="Nothing to complete."}); return
            end
            local line, matches = complete(text, math.floor(step))
            cb({ok=true,text=line,matches=matches})
            return
        end
        if data.action == "spawn" then
            -- The spawn menu's key, pressed in the page: the box steps aside
            -- (what was typed is kept for next time) and the menu opens.
            cb({ok=true})
            suspend_box()
            execute("ped open")
            return
        end
        local text = data.text
        if data.action ~= "send" or type(text) ~= "string" or #text > MAX_INPUT*4
            or (utf8.len(text) or math.huge) > MAX_INPUT or text:find("%c") then
            cb({ok=false,error="Use a single line of up to 200 characters."})
            return
        end
        cb({ok=true})
        close_box()
        send(text)
    end)
end

-- Whether the spawn menu's shortcut was pressed in a way it reaches the
-- menu while the box takes the typing: a key that types nothing (F3), or
-- a controller shortcut held with LB or RB. The key and the controller
-- press are told apart: Spawn on the A button that Accept also has stays
-- the box's, and confirms the message.
local function spawn_steps_aside(): boolean
	local reaches = input.action_types_nothing
	if type(reaches) ~= "function" then return false end
	if type(input.action_pad_pressed) == "function" and input.action_pad_pressed("spawn") then
		return reaches("spawn", true)
	end
	return action("spawn","f3","lb+left") and reaches("spawn", false)
end

local function keys()
    if web then
        if type(IsNuiFocused) == "function" and not IsNuiFocused() then close_box() end
        return
    end
	if not open then
		if action("chat","t","lb+right") then
			open_box("")
		elseif action("command_chat","slash") then
			open_box("/")
		end
		return
	end
	-- The spawn menu's shortcut works from here when it reaches the menu
	-- (F3): the menu opens itself, and the box steps aside, keeping what
	-- was typed for next time. Bound to a key that types (J), or a plain
	-- controller button, it is the box's, as the menu does not see it then.
	if spawn_steps_aside() then
		suspend_box()
		return
	end
	local done, line = false, nil
	for _, code in utf8.codes(input.typed()) do
		if code ~= 9 then tab_base = nil end -- typing starts a new completion
		if code == 13 then -- Enter
			done, line = true, typing
			break
		elseif code == 27 then -- Esc
			done = true
			break
		elseif code == 8 then -- Backspace
			typing = drop_last(typing)
		elseif code >= 32 and (utf8.len(typing) or 0) < MAX_INPUT then
			typing ..= utf8.char(code)
		end
	end
	if not done and input.pressed("tab") then
		if tab_base == nil then
			tab_base, tab_step = typing, 0
		else
			tab_step += 1
		end
		typing = (complete(tab_base :: string, tab_step))
	end
	-- Keys held from outside the window (tests) reach key states only.
	if not done and (input.pressed("escape") or action("back","escape","b")) then
		done = true
		elseif not done and (input.pressed("enter") or action("accept","enter")
        or (type(input.action_pad_pressed) == "function" and input.action_pad_pressed("secondary"))
        or (type(input.action_pad_pressed) ~= "function" and type(input.pad_pressed) == "function" and input.pad_pressed("x"))) then
		done, line = true, typing
	end
	if action("up","up","up") and #sent > 0 then
		if recall == nil then
			draft = typing
			recall = #sent
		else
			recall = math.max(1, recall - 1)
		end
		typing = sent[recall]
		tab_base = nil
	end
	if action("down","down","down") and recall ~= nil then
		tab_base = nil
		if recall < #sent then
			recall += 1
			typing = sent[recall]
		else
			recall = nil
			typing = draft
		end
	end
	if action("page_up","pageup") then
		scroll += 5
	end
	if action("page_down","pagedown") then
		scroll = math.max(0, scroll - 5)
	end
	if done then
		close_box()
		if line then
			send(line)
		end
	end
end

local function draw()
	local t = now()
	local all = {}
	local ids = show_ids()
	for _, l in lines do
		if open or t - l.at < FADE then
			for _, r in rows(as_shown(l.pieces, ids), COLUMNS) do
				table.insert(all, r)
			end
		end
	end
	if not open and #all == 0 then
		if shown then
			ui.hide("left")
			shown = false
		end
		return
	end
	local count = if open then ROWS_OPEN else ROWS_CLOSED
	scroll = math.min(scroll, math.max(0, #all - count))
	local last = #all - scroll
	local first = math.max(1, last - count + 1)
	local out = {}
	if open then
		local back = if scroll > 0 then ("  (" .. scroll .. " rows back)") else ""
		table.insert(out, { band = "title", spans = { { 0, "chat" .. back, "heading" }, { COLUMNS - 18, "/help Enter Esc", "dim" } } })
	end
	for i = first, last do
		table.insert(out, { band = "plain", spans = all[i] })
	end
	if open then
		local room = COLUMNS - 3
		local shownText = typing
		local length = utf8.len(typing) or 0
		if length > room then
			shownText = typing:sub(utf8.offset(typing, length - room + 1) or 1)
		end
		local cursor = if math.floor(t * 2) % 2 == 0 then "_" else " "
		table.insert(out, { band = "selected", spans = { { 0, "> ", "accent" }, { 2, shownText .. cursor, "heading" } } })
		-- Commands that fit what is typed after a /, or the players.
		local word = typing:match("^/(%S*)$")
		if word then
			local n = 0
			for _, s in known() do
				if n < 4 and s.name:sub(1, #word) == word:lower() then
					table.insert(out, { band = "plain", spans = { { 2, "/" .. s.name, "value" }, { 4 + #s.name, s.help, "dim" } } })
					n += 1
				end
			end
		elseif typing:sub(1, 1) == "/" then
			local _, matches = complete(tab_base or typing, 0)
			local first = if tab_base and #matches > 0 then (tab_step % #matches) + 1 else 1
			for i = first, math.min(first + 3, #matches) do
				table.insert(out, { band = "plain", spans = { { 2, matches[i], "value" } } })
			end
		end
	end
	ui.show("left", COLUMNS, out)
	shown = true
end

local function draw_web()
    local t = now()
    if t < next_web then return end
    next_web = t + 0.2
    local view = {}
    local interactive = open and web
    local max = interactive and ROWS_OPEN or ROWS_CLOSED
    local ids = show_ids()
    for i = #lines, 1, -1 do
        if #view >= max then break end
        if interactive or t - lines[i].at < FADE then table.insert(view, 1, as_shown(lines[i].pieces, ids)) end
    end
    local key = tostring(serial) .. ":" .. tostring(#view) .. ":" .. tostring(interactive) .. ":" .. tostring(ids)
    if key == last_web then return end
    local history, commands = {}, {}
    if interactive then
        for i = math.max(1, #sent - 19), #sent do table.insert(history, sent[i]) end
        local all = known()
        for i = 1, math.min(#all, 80) do
            local s = all[i]
            if type(s) == "table" and type(s.name) == "string" then
                table.insert(commands, {name=s.name:sub(1,48), help=type(s.help)=="string" and s.help:sub(1,120) or ""})
            end
        end
    end
    -- The page has the keys while it is open: it hands the spawn menu's back.
    local spawn_key = type(input.action_key) == "function" and input.action_key("spawn") or "F3"
    local sent_ok = SendNUIMessage({type="sixm-server-chat",open=interactive,
        edit=web_edit,session=web_open,lines=view,initial=interactive and typing or "",history=history,commands=commands,
        spawnKey=spawn_key})
    if sent_ok then last_web = key
    elseif interactive then local saved = typing; close_box(); open_box(saved, true) end
end

on("tick", function()
    if overlay() then suspend_box(); return end
	keys()
    if ready() and (not open or web) then
        if shown then ui.hide("left"); shown = false end
        draw_web()
    else
        last_web = ""
        draw()
    end
end)

on("resource_stopping", function()
	if open then
		close_box()
	end
	ui.hide("left")
end)
