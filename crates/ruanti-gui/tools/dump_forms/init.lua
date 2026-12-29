-- Writes every form a game shows into `forms.txt` in the world's folder.
--
-- Put this mod into the `worldmods` folder of a scratch world and start a server with
-- it. A made-up player places and clicks every node, uses every item, runs every
-- command and presses every button it finds; then the server stops. Point the variable
-- RUANTI_FORMS at the file to have the tests of this crate read it.

local out = {}
local order = {}
local function add(name, fs)
	if type(fs) ~= "string" or fs == "" then return end
	if out[fs] then return end
	out[fs] = true
	order[#order + 1] = { name = name or "", fs = fs }
end
core.show_formspec = function(pn, name, fs) add(name, fs) return true end

local function save()
	local f = assert(io.open(core.get_worldpath() .. "/forms.txt", "w"))
	for _, o in ipairs(order) do
		f:write("===== ", o.name, "\n", o.fs, "\n")
	end
	f:close()
end

-- For pictures of the forms: name, looks, highest count and description of every item.
local function save_items()
	local f = assert(io.open(core.get_worldpath() .. "/items.txt", "w"))
	for name, def in pairs(core.registered_items) do
		local image = def.inventory_image or ""
		if type(image) == "table" then image = image.name or "" end
		local tile = (def.tiles or {})[1]
		if image == "" and tile then image = type(tile) == "table" and (tile.name or "") or tile end
		local text = (def.description or ""):gsub("\n", " ")
		f:write(table.concat({ name, image, def.stack_max or 99, text }, "\t"), "\n")
	end
	f:close()
end

local function fake_meta()
	local t = {}
	local m = {}
	function m:get_string(k) return tostring(t[k] or "") end
	function m:set_string(k, v) t[k] = v end
	function m:get(k) return t[k] end
	function m:contains(k) return t[k] ~= nil end
	function m:get_int(k) return math.floor(tonumber(t[k]) or 0) end
	function m:set_int(k, v) t[k] = v end
	function m:get_float(k) return tonumber(t[k]) or 0 end
	function m:set_float(k, v) t[k] = v end
	function m:get_keys() local r = {} for k in pairs(t) do r[#r+1] = k end return r end
	function m:to_table() return { fields = t } end
	function m:from_table(x) t = x and x.fields or {} return true end
	return m
end

local POS = vector.new(0, 10, 0)
local function fake_player()
	local p = {}
	local meta = fake_meta()
	local inv = core.create_detached_inventory("fakeplayer", {})
	for l, n in pairs({ main = 36, craft = 9, craftpreview = 1, craftresult = 1, armor = 6, offhand = 1,
		sorter = 1, enderchest = 27, hand = 1, enchanting_lapis = 1, enchanting_item = 1, anvil = 3, stonecutter = 2, wieldhand=1 }) do
		inv:set_size(l, n)
	end
	inv:set_width("craft", 3)
	local props = { hp_max = 20, eye_height = 1.6, collisionbox = {0,0,0,1,1,1}, visual_size = {x=1,y=1}, textures = {"a.png"}, breath_max = 10 }
	local known = {
		get_player_name = function() return "fake" end,
		get_inventory = function() return inv end,
		get_meta = function() return meta end,
		get_pos = function() return vector.copy(POS) end,
		getpos = function() return vector.copy(POS) end,
		get_hp = function() return 20 end,
		get_breath = function() return 10 end,
		is_player = function() return true end,
		is_valid = function() return true end,
		get_player_control = function() return {} end,
		get_player_control_bits = function() return 0 end,
		get_look_dir = function() return vector.new(0, 0, 1) end,
		get_look_horizontal = function() return 0 end,
		get_look_vertical = function() return 0 end,
		get_velocity = function() return vector.new() end,
		get_player_velocity = function() return vector.new() end,
		get_properties = function() return table.copy(props) end,
		get_wielded_item = function() return ItemStack(p.wield or "") end,
		set_wielded_item = function() return true end,
		get_wield_index = function() return 1 end,
		get_wield_list = function() return "main" end,
		get_armor_groups = function() return { fleshy = 100 } end,
		get_physics_override = function() return { speed = 1, jump = 1, gravity = 1 } end,
		get_children = function() return {} end,
		get_attach = function() return nil end,
		get_eye_offset = function() return vector.new(), vector.new() end,
		get_fov = function() return 0 end,
		hud_get_hotbar_itemcount = function() return 9 end,
		hud_add = function() return 1 end,
		hud_get = function() return {} end,
		hud_get_flags = function() return {} end,
		get_nametag_attributes = function() return { color = { a=255,r=255,g=255,b=255 }, text = "" } end,
		get_bone_override = function() return {} end,
		get_lighting = function() return {} end,
		get_sky = function() return {} end,
		get_animation = function() return {x=0,y=0}, 0, 0, true end,
		get_local_animation = function() return {}, {}, {}, {}, 0 end,
		get_inventory_formspec = function() return p.fs or "" end,
		set_inventory_formspec = function(_, fs) p.fs = fs add("", fs) end,
		set_formspec_prepend = function(_, fs) p.prepend = fs add("PREPEND", fs) end,
		get_formspec_prepend = function() return p.prepend or "" end,
		get_luaentity = function() return nil end,
		get_guid = function() return "@fake" end,
	}
	setmetatable(p, { __index = function(_, k)
		return known[k] or (type(k) == "string" and (k:match("^[sg]et_") or k:match("^hud") or k:match("^add") or k:match("^respawn") or k:match("^override")) and function() end) or nil
	end })
	return p
end

local skip = { shutdown = true, clearobjects = true, kill = true, restart = true, deleteblocks = true, emergeblocks = true, fixlight = true }

core.register_on_mods_loaded(function()
	core.after(0, function()
		core.emerge_area(vector.new(-16, 0, -16), vector.new(16, 20, 16), function(_, _, left)
			if left > 0 then return end
			core.after(0.5, function()
				local ok, err = pcall(function()
					local cls = getmetatable(core.get_meta(POS))
					local set = cls.set_string
					cls.set_string = function(self, k, v)
						if k == "formspec" then add("", v) end
						return set(self, k, v)
					end
					local ft = cls.from_table
					cls.from_table = function(self, t)
						if t and t.fields and t.fields.formspec then add("", t.fields.formspec) end
						return ft(self, t)
					end
				end)
				print("hook", ok, err)
				local player = fake_player()
				local get_player = core.get_player_by_name
				core.get_player_by_name = function(n) if n == "fake" then return player end return get_player(n) end
				core.get_connected_players = function() return { player } end
				core.check_player_privs = function() return true, {} end
				core.get_player_privs = function() return setmetatable({ interact = true, server = true, give = true, creative = true }, {}) end
				core.get_player_information = function() return { protocol_version = 48, formspec_version = 8, lang_code = "en", version_string = "5.17.0", address = "127.0.0.1", ip_version=4 } end
				core.get_player_window_information = function() return { size = {x=1920,y=1080}, max_formspec_size = {x=25,y=14}, real_gui_scaling = 1, real_hud_scaling = 1 } end
				local fails = {}
				local function try(what, f, ...)
					if type(f) ~= "function" then return end
					local ok, err = pcall(f, ...)
					if not ok then fails[#fails + 1] = what .. ": " .. tostring(err):sub(1, 200) end
				end
				for i, f in ipairs(core.registered_on_joinplayers) do try("join" .. i, f, player, nil) end
				for i, f in ipairs(core.registered_on_newplayers) do try("new" .. i, f, player) end
				local n = 0
				for name, def in pairs(core.registered_nodes) do
					if name ~= "ignore" then
						local node = { name = name, param2 = 0 }
						try("set " .. name, core.set_node, POS, node)
						try("place " .. name, def.after_place_node, POS, player, ItemStack(name), { type = "node", under = POS, above = POS })
						try("click " .. name, def.on_rightclick, POS, node, player, ItemStack(""), { type = "node", under = POS, above = POS })
						n = n + 1
					end
				end
				core.set_node(POS, { name = "air" })
				for name, def in pairs(core.registered_items) do
					if def.type ~= "node" then
						player.wield = name
						local pt = { type = "nothing" }
						try("use " .. name, def.on_use, ItemStack(name), player, pt)
						try("second " .. name, def.on_secondary_use, ItemStack(name), player, pt)
						try("place " .. name, def.on_place, ItemStack(name), player, { type = "node", under = POS, above = POS })
					end
				end
				for name, def in pairs(core.registered_chatcommands) do
					if not skip[name] then
						try("cmd " .. name, def.func, "fake", "")
						if name:match("form") or name:match("test") then
							for i = 1, 20 do try("cmd " .. name, def.func, "fake", tostring(i)) end
						end
					end
				end
				-- press every button of every form found
				local i, tried = 1, 0
				while i <= #order and tried < 4000 do
					local q = order[i]
					i = i + 1
					for desc in q.fs:gmatch("button[%w_]*%[([^%]]*)%]") do
						local parts = desc:split(";", true)
						for _, idx in ipairs({ 3, 4 }) do
							local field = parts[idx]
							if field and field ~= "" and tried < 4000 then
								tried = tried + 1
								for j, f in ipairs(core.registered_on_player_receive_fields) do
									try("fields" .. j, f, player, q.name, { [field] = parts[idx + 1] or "x" })
								end
							end
						end
					end
					for desc in q.fs:gmatch("tabheader%[([^%]]*)%]") do
						local parts = desc:split(";", true)
						for _, idx in ipairs({ 2, 3 }) do
							for t = 1, #(parts[idx + 1] or ""):split(",", true) do
								for j, f in ipairs(core.registered_on_player_receive_fields) do
									try("tab" .. j, f, player, q.name, { [parts[idx]] = tostring(t) })
								end
							end
						end
					end
				end
				save()
				save_items()
				local f = io.open(core.get_worldpath() .. "/fails.txt", "w")
				f:write(table.concat(fails, "\n"))
				f:close()
				print("DUMPED", #order, "nodes", n, "tried", tried, "fails", #fails)
				core.request_shutdown("done")
			end)
		end)
	end)
end)
