-- Server side of ruanti-bot. The client sends orders as fields of the inventory form (these
-- are not limited in rate, as chat is) and gets answers as chat lines "RB <topic> key=value".
-- For clients that cannot do this, lines "<player> <order>" in the file ruanti_orders.txt of the
-- world do the same, and all but very long answers are in the server's log too.
-- Only for test worlds: anybody online may use it.

local ORIGIN = vector.new(0, 100, 0)
local SPAWN = vector.offset(ORIGIN, 0, 1, -12)
local SIZE = 16

local function say(player, topic, values)
	local parts = {}
	for k, v in pairs(values or {}) do
		parts[#parts + 1] = k .. "=" .. tostring(v):gsub("[ =]", "_")
	end
	table.sort(parts)
	local text = topic .. " " .. table.concat(parts, " ")
	core.chat_send_player(player:get_player_name(), "RB " .. text)
	if #text < 2000 then
		core.log("action", "RB " .. player:get_player_name() .. " " .. text)
	end
end

local function is_bot(player)
	return player and player:is_player() and player:get_player_name():sub(1, 3) == "bot"
end

local function first_node(test)
	local found = {}
	for name, def in pairs(core.registered_nodes) do
		if name ~= "" and test(name, def) then
			found[#found + 1] = name
		end
	end
	table.sort(found)
	return found[1]
end

-- Things of our own, the same in every game.
core.register_node("ruanti_test:block", {
	description = "Test block",
	tiles = {"ruanti_test_block.png"},
	groups = {dig_immediate = 3, oddly_breakable_by_hand = 3, handy = 1, building_block = 1},
	is_ground_content = false,
	_mcl_hardness = 0.1,
	_mcl_blast_resistance = 0,
})
-- Takes a second with the tool below, and nothing else digs it.
core.register_node("ruanti_test:hard", {
	description = "Test block that takes a second",
	tiles = {"ruanti_test_block.png^[multiply:#8080ff"},
	groups = {ruanti_test_slow = 1},
	is_ground_content = false,
	_mcl_hardness = -1,
	_mcl_blast_resistance = 0,
})
core.register_tool("ruanti_test:pick", {
	description = "Test tool",
	inventory_image = "ruanti_test_block.png",
	tool_capabilities = {
		full_punch_interval = 1,
		max_drop_level = 0,
		groupcaps = {ruanti_test_slow = {times = {1}, uses = 0, maxlevel = 1}},
	},
})
core.register_node("ruanti_test:chest", {
	description = "Test chest",
	tiles = {"ruanti_test_block.png^[brighten"},
	groups = {dig_immediate = 3, handy = 1},
	is_ground_content = false,
	_mcl_hardness = 0.1,
	_mcl_blast_resistance = 0,
	on_construct = function(pos)
		local meta = core.get_meta(pos)
		meta:set_string("formspec", "size[8,5]list[context;main;0,0;8,1;]field[1,2;3,1;text;Text;]" ..
			"list[current_player;main;0,3;8,1;]button[4,2;2,1;ok;OK]")
		meta:set_string("infotext", "Test chest")
		meta:get_inventory():set_size("main", 8)
	end,
	on_receive_fields = function(_, _, fields, sender)
		say(sender, "node_fields", {text = fields.text, ok = fields.ok, quit = fields.quit})
	end,
	on_metadata_inventory_put = function(_, list, index, stack, player)
		say(player, "node_put", {list = list, index = index, item = stack:get_name(), count = stack:get_count()})
	end,
	on_metadata_inventory_take = function(_, list, index, stack, player)
		say(player, "node_take", {list = list, index = index, item = stack:get_name(), count = stack:get_count()})
	end,
})
core.register_node("ruanti_test:ladder", {
	description = "Test ladder",
	drawtype = "signlike",
	paramtype = "light",
	paramtype2 = "wallmounted",
	tiles = {"ruanti_test_block.png"},
	walkable = false,
	climbable = true,
	selection_box = {type = "wallmounted"},
	groups = {dig_immediate = 3, handy = 1},
	_mcl_hardness = 0.1,
	_mcl_blast_resistance = 0,
})
core.register_node("ruanti_test:slab", {
	description = "Test slab",
	drawtype = "nodebox",
	paramtype = "light",
	node_box = {type = "fixed", fixed = {-0.5, -0.5, -0.5, 0.5, 0, 0.5}},
	tiles = {"ruanti_test_block.png"},
	groups = {dig_immediate = 3, handy = 1},
	_mcl_hardness = 0.1,
	_mcl_blast_resistance = 0,
})
core.register_craftitem("ruanti_test:part", {
	description = "Test part",
	inventory_image = "ruanti_test_block.png",
	on_use = function(_, user, pointed)
		say(user, "use", {type = pointed.type})
	end,
	on_secondary_use = function(_, user, pointed)
		say(user, "secondary_use", {type = pointed.type})
	end,
})
core.register_craftitem("ruanti_test:whole", {
	description = "Test whole",
	inventory_image = "ruanti_test_block.png",
})
core.register_craft({
	output = "ruanti_test:whole 2",
	recipe = {{"ruanti_test:part", "ruanti_test:part"}},
})
core.register_alias("ruanti_test:old_block", "ruanti_test:block")

core.register_entity("ruanti_test:mob", {
	initial_properties = {
		visual = "cube",
		textures = {"ruanti_test_block.png", "ruanti_test_block.png", "ruanti_test_block.png",
			"ruanti_test_block.png", "ruanti_test_block.png", "ruanti_test_block.png"},
		collisionbox = {-0.4, -0.4, -0.4, 0.4, 0.4, 0.4},
		selectionbox = {-0.4, -0.4, -0.4, 0.4, 0.4, 0.4},
		hp_max = 10,
		static_save = false,
		infotext = "Test mob",
	},
	on_punch = function(_, puncher, _, _, _, damage)
		if is_bot(puncher) then
			say(puncher, "mob_punched", {damage = damage})
		end
	end,
	on_rightclick = function(_, clicker)
		say(clicker, "mob_clicked", {})
	end,
})

-- What happened, as seen by the server.
core.register_on_dignode(function(pos, old, digger)
	if is_bot(digger) then
		say(digger, "dug", {pos = core.pos_to_string(pos), node = old.name})
	end
end)
core.register_on_placenode(function(pos, new, placer)
	if is_bot(placer) then
		say(placer, "placed", {pos = core.pos_to_string(pos), node = new.name, param2 = new.param2})
	end
end)
core.register_on_cheat(function(player, cheat)
	if is_bot(player) then
		say(player, "cheat", {type = cheat.type})
	end
end)
core.register_on_player_hpchange(function(player, change, reason)
	if is_bot(player) then
		say(player, "hpchange", {change = change, type = reason.type, from = reason.from})
	end
end, false)
core.register_on_dieplayer(function(player)
	if is_bot(player) then
		say(player, "died", {})
	end
end)
-- Where on the arena the players stand who asked for it, also after they have died.
local homes = {}

core.register_on_respawnplayer(function(player)
	if is_bot(player) then
		say(player, "respawned", {})
		core.after(0, function()
			if player:is_valid() and homes[player:get_player_name()] then
				player:set_pos(homes[player:get_player_name()])
			end
		end)
	end
end)
core.register_on_player_inventory_action(function(player, action, _, info)
	if is_bot(player) then
		say(player, "inventory_action", {action = action, from = info.from_list, to = info.to_list, count = info.count})
	end
end)
core.register_on_craft(function(stack, player)
	if is_bot(player) then
		say(player, "crafted", {item = stack:get_name(), count = stack:get_count()})
	end
end)
core.register_on_chat_message(function(name, message)
	local player = core.get_player_by_name(name)
	if is_bot(player) then
		say(player, "heard", {message = message, length = #message})
	end
end)
core.register_on_modchannel_message(function(channel, sender, message)
	local player = core.get_player_by_name(sender)
	if is_bot(player) then
		say(player, "channel_heard", {channel = channel, message = message})
	end
end)

local function build_arena()
	local function put(x, y, z, node)
		core.set_node(vector.offset(ORIGIN, x, y, z), node)
	end
	local block, air = {name = "ruanti_test:block"}, {name = "air"}
	for x = -SIZE, SIZE do
		for z = -SIZE, SIZE do
			for y = 1, 12 do
				if core.get_node(vector.offset(ORIGIN, x, y, z)).name ~= "air" then
					put(x, y, z, air)
				end
			end
			put(x, 0, z, block)
			put(x, -1, z, block)
			put(x, -2, z, block)
		end
	end
	-- East lane: a step to climb, slabs to walk up, something to jump over.
	for x = 5, 7 do
		put(x, 1, -6, {name = "ruanti_test:slab"})
		put(x, 1, -5, block)
		put(x, 1, -4, block)
		put(x, 1, 2, block)
	end
	-- West lane: a ladder on a wall.
	for y = 1, 6 do
		put(-6, y, -4, block)
		put(-6, y, -5, {name = "ruanti_test:ladder", param2 = 4})
	end
	-- A pool two deep.
	local water = core.registered_aliases["mapgen_water_source"] or
		first_node(function(_, def) return def.liquidtype == "source" and def.drowning > 0 end)
	for x = 10, 14 do
		for z = -8, 4 do
			put(x, 0, z, {name = water})
			put(x, -1, z, {name = water})
		end
	end
end

local huds, sounds, spawners, mobs = {}, {}, {}, {}
local orders = {}

-- Tests that run at the same time share the arena, so it is not built again under their feet.
local built_at
local is_building = false

-- Tests that run at the same time each take a place of their own, so that nobody is in the way.
function orders.arena(player, p)
	local home = p[2] and vector.offset(ORIGIN, tonumber(p[1]), 1, tonumber(p[2])) or SPAWN
	homes[player:get_player_name()] = home
	if is_building then
		core.after(0.2, function()
			if player:is_valid() then
				orders.arena(player, p)
			end
		end)
		return
	elseif built_at and core.get_us_time() - built_at < 60e6 then
		player:set_pos(home)
		say(player, "arena", {})
		return
	end
	built_at, is_building = core.get_us_time(), true
	core.emerge_area(vector.offset(ORIGIN, -32, -32, -32), vector.offset(ORIGIN, 32, 32, 32),
		function(_, _, left)
			if left == 0 then
				build_arena()
				is_building = false
				if player:is_valid() then
					player:set_pos(home)
					say(player, "arena", {})
				end
			end
		end)
end

function orders.spawn(player)
	player:set_pos(SPAWN)
	player:set_look_horizontal(0)
	player:set_look_vertical(0)
	say(player, "spawn", {})
end

function orders.go(player, p)
	player:set_pos(vector.offset(ORIGIN, tonumber(p[1]), tonumber(p[2]), tonumber(p[3])))
	player:set_look_horizontal(math.rad(tonumber(p[4] or 0)))
	player:set_look_vertical(math.rad(tonumber(p[5] or 0)))
	say(player, "go", {})
end

function orders.state(player)
	local pos, c = player:get_pos(), player:get_player_control()
	local info = core.get_player_information(player:get_player_name())
	local window = core.get_player_window_information(player:get_player_name()) or {}
	say(player, "state", {
		x = pos.x, y = pos.y, z = pos.z, hp = player:get_hp(), breath = player:get_breath(),
		yaw = math.deg(player:get_look_horizontal()), pitch = math.deg(player:get_look_vertical()),
		wield = player:get_wield_index(), protocol = info.protocol_version,
		version = info.version_string, keys = player:get_player_control_bits(),
		lang = info.lang_code, sneak = c.sneak, zoom = c.zoom, dig = c.dig, width = window.size and window.size.x,
		formspec_width = window.max_formspec_size and window.max_formspec_size.x,
		speed = c.movement_x and vector.new(c.movement_x, 0, c.movement_y):length(),
	})
end

-- ruanti_test_tone.ogg is one second of 440 Hz, mono.
local tones = {}

function orders.tone(player, p)
	local name = player:get_player_name()
	if p[1] == "loop" then
		tones[name] = core.sound_play("ruanti_test_tone", {
			to_player = name, loop = true, gain = tonumber(p[2]), pitch = tonumber(p[3]),
			pos = p[4] and vector.offset(ORIGIN, tonumber(p[4]), tonumber(p[5]), tonumber(p[6])),
			max_hear_distance = 100,
		})
	elseif p[1] == "once" then
		core.sound_play("ruanti_test_tone", {to_player = name, gain = 1}, true)
	elseif p[1] == "mob" then
		tones[name] = core.sound_play("ruanti_test_tone", {
			to_player = name, loop = true, object = mobs[name], max_hear_distance = 100,
		})
	elseif p[1] == "fade" then
		core.sound_fade(tones[name], tonumber(p[2]), tonumber(p[3]))
	elseif p[1] == "stop" then
		core.sound_stop(tones[name])
	end
	say(player, "tone", {what = p[1]})
end

-- In parts, because chat lines have at most 65535 characters.
function orders.defs(player)
	local items, ids = 0, {}
	for name in pairs(core.registered_items) do
		items = items + 1
		if core.registered_nodes[name] then
			ids[#ids + 1] = core.get_content_id(name) .. ":" .. name
		end
	end
	for i = 1, #ids, 500 do
		say(player, "def_ids", {ids = table.concat(ids, ",", i, math.min(i + 499, #ids))})
	end
	say(player, "defs", {items = items, nodes = #ids})
end

-- Content, light and param2 of a map block.
function orders.block(player, p)
	local min = vector.new(tonumber(p[1]), tonumber(p[2]), tonumber(p[3])) * 16
	local vm = core.get_voxel_manip(min, min + vector.new(15, 15, 15))
	local emin, emax = vm:get_emerged_area()
	local area = VoxelArea(emin, emax)
	local data, light, param2 = vm:get_data(), vm:get_light_data(), vm:get_param2_data()
	local out = {}
	for i in area:iterp(min, min + vector.new(15, 15, 15)) do
		out[#out + 1] = data[i] .. "." .. light[i] .. "." .. param2[i]
	end
	say(player, "block", {nodes = table.concat(out, ",")})
end

function orders.node(player, p)
	local pos = vector.new(tonumber(p[1]), tonumber(p[2]), tonumber(p[3]))
	say(player, "node", {name = core.get_node(pos).name})
end

function orders.put(player, p)
	local pos = vector.offset(ORIGIN, tonumber(p[1]), tonumber(p[2]), tonumber(p[3]))
	core.set_node(pos, {name = p[4], param2 = tonumber(p[5] or 0)})
	say(player, "put", {pos = core.pos_to_string(pos)})
end

function orders.swap(player, p)
	local pos = vector.offset(ORIGIN, tonumber(p[1]), tonumber(p[2]), tonumber(p[3]))
	core.swap_node(pos, {name = p[4]})
	say(player, "swap", {})
end

function orders.items(player)
	local inv = player:get_inventory()
	for _, list in ipairs({"main", "craft", "craftresult"}) do
		for i = 1, inv:get_size(list) do
			inv:set_stack(list, i, "")
		end
	end
	inv:set_stack("main", 1, "ruanti_test:old_block 20")
	inv:set_stack("main", 2, "ruanti_test:part 6")
	inv:set_stack("main", 3, "ruanti_test:chest 2")
	inv:set_stack("main", 8, "ruanti_test:pick")
	if inv:get_size("craft") < 4 then
		inv:set_size("craft", 9)
		inv:set_width("craft", 3)
	end
	say(player, "items", {main = inv:get_size("main"), craft = inv:get_size("craft")})
end

function orders.list(player, p)
	local out = {}
	for i, stack in ipairs(player:get_inventory():get_list(p[1])) do
		out[i] = stack:is_empty() and "-" or stack:get_name() .. ":" .. stack:get_count()
	end
	say(player, "list", {items = table.concat(out, ",")})
end

function orders.hp(player, p)
	player:set_hp(tonumber(p[1]))
end

function orders.grant(player, p)
	local privs = {}
	for _, name in ipairs(p) do
		privs[name] = true
	end
	core.set_player_privs(player:get_player_name(), privs)
	say(player, "grant", {})
end

function orders.hud(player)
	local add = function(def) return player:hud_add(def) end
	huds = {
		add({type = "text", name = "ruanti", position = {x = 0.5, y = 0.25}, text = "hello", number = 0xFF00FF,
			alignment = {x = 1, y = -1}, offset = {x = 3, y = 4}, z_index = 7, style = 5}),
		add({type = "statbar", position = {x = 0, y = 1}, text = "ruanti_test_block.png",
			text2 = "ruanti_test_block.png", number = 13, item = 20, size = {x = 24, y = 24}}),
		add({type = "waypoint", name = "there", text = "m", number = 1, world_pos = {x = 1, y = 2, z = 3}}),
	}
	player:hud_change(huds[1], "text", "changed")
	player:hud_change(huds[1], "position", {x = 0.75, y = 0.5})
	player:hud_change(huds[3], "world_pos", {x = 4, y = 5, z = 6})
	player:hud_remove(huds[2])
	player:hud_set_flags({crosshair = false, minimap = true, minimap_radar = true})
	player:hud_set_hotbar_itemcount(7)
	player:hud_set_hotbar_image("ruanti_test_block.png")
	player:hud_set_hotbar_selected_image("ruanti_test_block.png^[invert:rgb")
	player:set_minimap_modes({{type = "off"}, {type = "surface", size = 200}, {type = "radar", size = 100},
		{type = "texture", texture = "ruanti_test_block.png", scale = 2}}, 1)
	say(player, "hud", {a = huds[1], b = huds[2], c = huds[3]})
end

function orders.hud_reset(player)
	player:hud_remove(huds[1])
	player:hud_remove(huds[3])
	player:hud_set_flags({crosshair = true})
	player:hud_set_hotbar_itemcount(9)
	say(player, "hud_reset", {})
end

function orders.sky(player)
	player:set_sky({type = "plain", base_color = "#102030", clouds = false,
		fog = {fog_distance = 80, fog_start = 0.25, fog_color = "#405060"}})
	player:set_sun({visible = false, scale = 2})
	player:set_moon({texture = "ruanti_test_block.png", scale = 3})
	player:set_stars({count = 77, star_color = "#FF000080", scale = 0.5})
	player:set_clouds({density = 0.6, height = 200, thickness = 9, speed = {x = 3, z = -4}})
	player:set_lighting({saturation = 0.5, shadows = {intensity = 0.25},
		exposure = {luminance_min = -2}, bloom = {intensity = 0.125}, volumetric_light = {strength = 0.5}})
	player:override_day_night_ratio(0.25)
	core.set_timeofday(0.5)
	say(player, "sky", {})
end

function orders.sky_reset(player)
	player:set_sky()
	player:set_sun()
	player:set_moon()
	player:set_stars()
	player:set_clouds()
	player:set_lighting()
	player:override_day_night_ratio(nil)
	say(player, "sky_reset", {})
end

function orders.camera(player)
	player:set_fov(50, false, 0)
	player:set_eye_offset(vector.new(1, 2, 3), vector.new(4, 5, 6), vector.new(-1, -2, -3))
	if player.set_camera then
		player:set_camera({mode = "third"})
	end
	player:set_local_animation({x = 0, y = 79}, {x = 168, y = 187}, {x = 189, y = 198}, {x = 200, y = 219}, 30)
	player:set_formspec_prepend("bgcolor[#123456]")
	player:set_inventory_formspec("size[3,2]button_exit[0,0;2,1;quit;Quit]")
	say(player, "camera", {can_set = player.set_camera ~= nil})
end

function orders.camera_reset(player)
	player:set_fov(0, false, 0)
	player:set_eye_offset()
	if player.set_camera then
		player:set_camera({mode = "any"})
	end
	say(player, "camera_reset", {})
end

function orders.move(player)
	player:set_physics_override({speed = 1.5, jump = 1.25, gravity = 0.5})
	player:add_velocity(vector.new(0, 6, 0))
	if player.add_pos then
		player:add_pos(vector.new(1, 0, 0))
	end
	say(player, "move", {})
end

function orders.move_reset(player)
	player:set_physics_override({speed = 1, jump = 1, gravity = 1})
	say(player, "move_reset", {})
end

function orders.sound(player)
	local name = player:get_player_name()
	local loop = core.sound_play("ruanti_test_none", {to_player = name, loop = true, gain = 0.5})
	core.sound_play("ruanti_test_none", {to_player = name, pos = player:get_pos(), pitch = 2}, true)
	core.sound_fade(loop, 1, 0.25)
	core.sound_stop(loop)
	local short = core.sound_play("ruanti_test_none", {to_player = name, object = player})
	say(player, "sound", {loop = loop, short = short})
end

function orders.particles(player)
	local name = player:get_player_name()
	core.add_particle({pos = player:get_pos(), velocity = vector.new(1, 2, 3), expirationtime = 2, size = 3,
		texture = "ruanti_test_block.png", glow = 5, playername = name})
	local id = core.add_particlespawner({amount = 10, time = 0, pos = {min = vector.zero(), max = vector.new(1, 1, 1)},
		vel = vector.new(0, 1, 0), exptime = 1, size = {min = 1, max = 2}, texture = "ruanti_test_block.png",
		playername = name, attached = player})
	core.delete_particlespawner(id, name)
	say(player, "particles", {id = id})
end

function orders.mob(player, p)
	local mob = core.add_entity(vector.offset(ORIGIN, tonumber(p[1]), tonumber(p[2]), tonumber(p[3])), "ruanti_test:mob")
	mobs[player:get_player_name()] = mob
	mob:set_armor_groups({fleshy = 100, punch_operable = 1})
	core.after(0.2, function()
		if not mob:is_valid() then return end
		mob:set_velocity(vector.new(0, 0, 0))
		mob:set_animation({x = 1, y = 9}, 12, 0.1, true)
		mob:set_animation_frame_speed(24)
		mob:set_sprite({x = 0, y = 0}, 1, 1, false)
		mob:set_texture_mod("^[brighten")
		if mob.set_bone_override then
			mob:set_bone_override("Head", {position = {vec = vector.new(1, 2, 3), interpolation = 0.5}})
		end
		mob:set_properties({nametag = "Bob"})
		if player:is_valid() then
			say(player, "mob", {})
		end
	end)
end

function orders.mob_attach(player)
	local mob = mobs[player:get_player_name()]
	mob:set_attach(player, "", vector.new(0, 15, 0), vector.zero())
	say(player, "mob_attach", {})
end

function orders.mob_remove(player)
	local mob = mobs[player:get_player_name()]
	if mob then
		mob:remove()
	end
	say(player, "mob_remove", {})
end

function orders.ride(player)
	local mob = mobs[player:get_player_name()]
	mob:set_detach()
	player:set_attach(mob, "", vector.new(0, 10, 0), vector.zero())
	mob:set_velocity(vector.new(0, 0, 2))
	say(player, "ride", {})
end

function orders.unride(player)
	player:set_detach()
	say(player, "unride", {})
end

function orders.form(player)
	core.show_formspec(player:get_player_name(), "ruanti_test:form", "size[4,3]field[1,1;2,1;name;Name;]button_exit[1,2;2,1;ok;OK]")
	say(player, "form", {})
end

function orders.close_form(player)
	core.close_formspec(player:get_player_name(), "ruanti_test:form")
	say(player, "close_form", {})
end

function orders.detached(player)
	local inv = core.create_detached_inventory("ruanti_test", {}, player:get_player_name())
	inv:set_size("main", 4)
	inv:set_stack("main", 2, "ruanti_test:part 3")
	core.create_detached_inventory("ruanti_test_gone", {}, player:get_player_name()):set_size("main", 1)
	core.remove_detached_inventory("ruanti_test_gone")
	say(player, "detached", {})
end

function orders.push_media(player)
	local file = io.open(core.get_modpath("ruanti_test") .. "/pushed.png.bin", "rb")
	local data = file:read("*a")
	file:close()
	-- A name of its own each time: a server only takes a name once.
	local name = "ruanti_pushed_" .. core.get_us_time() .. ".png"
	core.dynamic_add_media({filename = name, filedata = data, to_player = player:get_player_name()}, function(who)
		local receiver = core.get_player_by_name(who)
		if receiver then
			say(receiver, "media_received", {name = name})
		end
	end)
	say(player, "push_media", {name = name})
end

function orders.channel(player)
	local channel = core.mod_channel_join("ruanti_test")
	core.after(0.1, function()
		channel:send_all("from the server")
	end)
	say(player, "channel", {})
end

function orders.link(player)
	core.show_formspec(player:get_player_name(), "ruanti_test:link",
		"formspec_version[6]size[8,4]button_url[1,1;6,1;go;A page;https://example.invalid/page?a=1]" ..
		-- Looks like another site, is long, and has a letter that turns the text around.
		"button_url[1,2.2;6,0.7;long;A trap;https://luanti.org@example.invalid/\226\128\174" ..
		("0123456789/"):rep(40) .. "]" ..
		"button_url[1,3;6,0.7;script;Not a page;javascript:window.__trapped=1]")
	say(player, "link", {})
end

function orders.chatter(player)
	core.chat_send_all("to everyone")
	core.chat_send_player(player:get_player_name(), core.colorize("#ff0000", "in colour"))
	say(player, "chatter", {})
end

function orders.kick(player, words)
	core.kick_player(player:get_player_name(), words[1] and table.concat(words, " ") or "out you go")
end

core.register_on_player_receive_fields(function(player, form, fields)
	if not is_bot(player) then
		return
	end
	if fields.ruanti_test then
		local words = fields.ruanti_test:split(" ")
		local order = table.remove(words, 1)
		if orders[order] then
			orders[order](player, words)
		else
			say(player, "unknown", {order = order})
		end
		return true
	end
	say(player, "fields", {form = form, name = fields.name, ok = fields.ok, quit = fields.quit})
end)

local ORDER_FILE = core.get_worldpath() .. "/ruanti_orders.txt"

core.register_globalstep(function()
	local file = io.open(ORDER_FILE, "r")
	if not file then
		return
	end
	local text = file:read("*a")
	file:close()
	os.remove(ORDER_FILE)
	for line in text:gmatch("[^\n]+") do
		local words = line:split(" ")
		local player = core.get_player_by_name(table.remove(words, 1))
		local order = orders[table.remove(words, 1)]
		if order and is_bot(player) then
			order(player, words)
		else
			core.log("warning", "RB cannot do: " .. line)
		end
	end
end)
