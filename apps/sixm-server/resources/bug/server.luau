--!strict
-- /bug <what happened>: kept in store.json as "r<number>" with the player's
-- place, who else was here and when. Read them with `bugs` in the server's
-- console, or from store.json. One report each 20 seconds per player;
-- admins don't wait.

local COOLDOWN = 20
local MOST = 300
local last: { [number]: number } = {}

local function around(id: number, me: any): { string }
	local out: { string } = {}
	for _, p in players() do
		if p.id ~= id then
			local d = ""
			if p.pos and me.pos then
				local dx, dy = p.pos.x - me.pos.x, p.pos.y - me.pos.y
				d = string.format(" %dm", math.floor(math.sqrt(dx * dx + dy * dy)))
			end
			table.insert(out, "#" .. p.id .. d)
		end
	end
	return out
end

register_command("bug", function(src: number, args: { string }, raw: string)
	local p = player(src)
	if not p then
		return
	end
	local text = string.gsub(raw, "^%s*%S+%s*", "")
	text = string.sub(text, 1, MOST)
	if #args == 0 or text == "" then
		notice(src, "say what happened: /bug the car sank into the road when I got in")
		return
	end
	if last[src] and now() - last[src] < COOLDOWN and not is_admin(src) then
		notice(src, "wait a moment before sending another report")
		return
	end
	last[src] = now()
	local n = (store.get("count") or 0) + 1
	store.set("count", n)
	store.set("r" .. n, {
		n = n,
		up = math.floor(now()),
		by = p.name,
		key = string.sub(p.key, 1, 8),
		zone = p.zone,
		pos = p.pos,
		others = around(src, p),
		text = text,
		status = "new",
	})
	notice(src, "bug report #" .. n .. " saved, thank you")
	-- The reporter's game sends what it saw just before (its flight recorder).
	net.emit(src, "sixm:flightreq", tostring(n))
	print("bug #" .. n .. " from #" .. src .. ": " .. text)
end, { help = "report a bug: /bug <what happened>", usage = "/bug <what happened>",
	details = { "what happened: up to 300 characters, e.g. /bug the car sank into the road", "one report every 20 seconds; admins don't wait" } })

register_command("bugs", function(src: number, args: { string })
	local count = store.get("count") or 0
	local from = math.max(1, count - 9)
	for n = from, count do
		local r = store.get("r" .. n)
		if r then
			print("#" .. n .. " [" .. tostring(r.status) .. "] " .. tostring(r.text))
		end
	end
	if count == 0 then
		print("no bug reports")
	end
end, { help = "the latest bug reports", restricted = true, usage = "/bugs",
	details = { "prints the ten latest reports in the server log" } })
