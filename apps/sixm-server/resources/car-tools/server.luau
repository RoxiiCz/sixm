-- Host policy: admin, all or off. Anything else also disables both.
local ACCESS = "admin"
local last, pages = {}, {}

net.on("car-tools:page", function(src)
    if not src or src <= 0 or not player(src) then return end
    local t = now()
    if pages[src] and t - pages[src] < 2 then return end
    pages[src] = t
    if ACCESS == "all" or ACCESS == "admin" then net.emit(src, "car-tools:page", ACCESS) end
end)

local function tool(name)
    return function(src)
        if src <= 0 or not player(src) then return end
        local function deny(text)
            net.emit(src, "chat:add", {kind="system", text=text})
        end
        if ACCESS ~= "all" and not (ACCESS == "admin" and is_admin(src)) then
            return deny("You can't use car tools here.")
        end
        local t = now()
        if last[src] and t - last[src] < 5 and not is_admin(src) then return deny("Wait a moment before using car tools again.") end
        last[src] = t
        net.emit(src, "car-tools:use", name)
    end
end
register_command("fix", tool("fix"), {help="Repair the car you are driving.", usage="/fix",
	details={"no values: repairs the car you are driving"}})
register_command("flip", tool("flip"), {help="Turn your overturned car upright.", usage="/flip",
	details={"no values: turns the car you are in upright"}})
on("player_left", function(p) last[p.id], pages[p.id] = nil, nil end)
