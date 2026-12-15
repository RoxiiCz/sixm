--!strict
-- /car [model] makes a shared car in front of the player; /dv removes it.
-- The hub tracks inherited cars and replaces only empty ones.

local WAIT = 3 -- seconds between a player's cars (admins don't wait)

-- Models by name. Any other is given as its 64-bit hash in hex.
local MODELS: { [string]: string } = {
	tulip = "3d45e1e69ec09232",
}

local last: { [number]: number } = {}

local function say(to: number, text: string)
	net.emit(to, "chat:add", { kind = "system", text = text })
end

register_command("car", function(src, args)
	if src == 0 then
		return print("/car is for players")
	end
	if last[src] and now() - last[src] < WAIT and not is_admin(src) then
		return say(src, "wait a moment before another car")
	end
	local wanted = (args[1] or "tulip"):lower()
	local model = MODELS[wanted] or wanted:gsub("^0x", "")
	if #model == 0 or #model > 16 or not model:match("^%x+$") or model:match("^0+$") then
		return say(src, "Unknown vehicle. Use F3, /car tulip, or /car with a valid model hash.")
	end
	last[src] = now()
	local car = spawn_car(src, model, { handoff = true })
	if not car then
		print("spawn rejected player=" .. src .. " model=" .. model)
		return say(src, "Server could not register your car. Move a little, or remove an old car with /dv and try again.")
	end
	say(src, "Car #" .. car .. " registered. Waiting for the game to create it.")
end, { help = "a car in front of you: /car [model hash]", usage = "/car [tulip or model hash]",
	details = { "nothing or tulip: the stock car", "model hash: a vehicle's hash in hex, e.g. /car 3d45e1e69ec09232 (F3 lists them)" },
	complete = { { "tulip" } } })

register_command("dv", function(src)
	say(src, remove_held_car(src) and "your car is gone" or "you have no car from /car")
end, { help = "removes your /car car", usage = "/dv", details = { "no values: removes the car /car gave you" } })

on("player_left", function(p)
	last[p.id] = nil
end)
