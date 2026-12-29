-- Makes the server send one of every packet, with values that tests/captured.rs knows.
-- What the server understood of our own packets comes back as chat messages.

local S = core.serialize

core.register_node("proto:full", {
	description = "Full\nnode",
	short_description = "Full",
	groups = {cracky = 3, neg = -5},
	drawtype = "mesh",
	mesh = "proto.obj",
	visual_scale = 1.5,
	tiles = {
		{name = "a.png", backface_culling = false, align_style = "world", scale = 4,
			color = "#102030", tileable_vertical = false},
		{name = "b.png", animation = {type = "vertical_frames", aspect_w = 16, aspect_h = 8, length = 2.5}},
		{name = "c.png", animation = {type = "sheet_2d", frames_w = 3, frames_h = 4, frame_length = 0.25}},
	},
	overlay_tiles = {"", "over.png"},
	special_tiles = {"special.png"},
	use_texture_alpha = "blend",
	color = "#AABBCC",
	palette = "pal.png",
	inventory_image = "inv.png",
	inventory_overlay = "invover.png",
	wield_image = "wield.png",
	wield_overlay = "wieldover.png",
	wield_scale = {x = 1, y = 2, z = 0.5},
	paramtype = "light",
	paramtype2 = "colorfacedir",
	waving = 2,
	connect_sides = {"top", "left"},
	post_effect_color = {a = 64, r = 1, g = 2, b = 3},
	post_effect_color_shaded = true,
	leveled = 7,
	leveled_max = 99,
	sunlight_propagates = true,
	light_source = 9,
	is_ground_content = false,
	walkable = false,
	pointable = "blocking",
	diggable = false,
	climbable = true,
	buildable_to = true,
	on_rightclick = function() end,
	damage_per_second = 4,
	move_resistance = 3,
	liquid_move_physics = true,
	drowning = 2,
	floodable = true,
	node_box = {type = "fixed", fixed = {{-0.5, -0.5, -0.5, 0.5, 0, 0.5}, {-0.25, 0, -0.25, 0.25, 0.5, 0.25}}},
	selection_box = {type = "wallmounted",
		wall_top = {-0.5, 0.25, -0.5, 0.5, 0.5, 0.5},
		wall_bottom = {-0.5, -0.5, -0.5, 0.5, -0.25, 0.5},
		wall_side = {-0.5, -0.5, -0.5, -0.25, 0.5, 0.5}},
	collision_box = {type = "leveled", fixed = {-0.5, -0.5, -0.5, 0.5, 0.5, 0.5}},
	sounds = {
		footstep = {name = "step", gain = 0.5, pitch = 1.25, fade = 0.75},
		dig = "digsound",
		dug = {name = "dug", gain = 0.25},
		place = {name = "place", gain = 0.125},
		place_failed = "placefailed",
	},
	node_dig_prediction = "proto:source",
	node_placement_prediction = "air",
	place_param2 = 11,
	stack_max = 42,
	range = 7.5,
	liquids_pointable = true,
})

local side = function(n) return {-n / 16, 0, 0, n / 16, 0.5, 0.5} end
core.register_node("proto:connected", {
	drawtype = "nodebox",
	tiles = {"a.png"},
	use_texture_alpha = "clip",
	connects_to = {"proto:full", "group:liquidish"},
	node_box = {
		type = "connected",
		fixed = side(1),
		connect_top = side(2), connect_bottom = side(3), connect_front = side(4),
		connect_left = side(5), connect_back = side(6), connect_right = side(7),
		disconnected_top = side(8), disconnected_bottom = side(9), disconnected_front = side(10),
		disconnected_left = side(11), disconnected_back = side(12), disconnected_right = side(13),
		disconnected = side(14), disconnected_sides = {side(15), side(16)},
	},
})

for _, kind in ipairs({"source", "flowing"}) do
	core.register_node("proto:" .. kind, {
		drawtype = kind == "source" and "liquid" or "flowingliquid",
		tiles = {"liquid.png"},
		special_tiles = {"liquid1.png", "liquid2.png"},
		paramtype2 = kind == "flowing" and "flowingliquid" or nil,
		groups = {liquidish = 1},
		liquidtype = kind,
		liquid_alternative_source = "proto:source",
		liquid_alternative_flowing = "proto:flowing",
		liquid_viscosity = 5,
		liquid_renewable = false,
		liquid_range = 3,
		walkable = false,
	})
end

core.register_tool("proto:tool", {
	description = "Tool",
	inventory_image = "tool.png",
	groups = {tool = 1},
	tool_capabilities = {
		full_punch_interval = 1.5,
		max_drop_level = 2,
		groupcaps = {cracky = {times = {[1] = 4, [3] = 1.25}, uses = 30, maxlevel = 3}},
		damage_groups = {fleshy = 6},
		punch_attack_uses = 77,
	},
	pointabilities = {
		nodes = {["proto:full"] = true, ["group:cracky"] = "blocking"},
		objects = {["proto:entity"] = false, ["group:fleshy"] = true},
	},
	wear_color = {blend = "linear", color_stops = {[0] = "#ff0000", [0.5] = "#00ff0080"}},
	touch_interaction = {pointed_nothing = "long_dig_short_place", pointed_node = "short_dig_long_place",
		pointed_object = "user"},
	sound = {punch_use = {name = "use", gain = 0.5}, punch_use_air = "useair"},
	on_use = function(itemstack, user, pointed)
		core.chat_send_player(user:get_player_name(), "use " .. pointed.type)
	end,
})

core.register_craftitem("proto:animated", {
	inventory_image = {name = "anim.png",
		animation = {type = "vertical_frames", aspect_w = 1, aspect_h = 2, length = 3}},
})
core.register_alias("proto:old", "proto:tool")

core.register_entity("proto:entity", {
	initial_properties = {
		hp_max = 12, physical = true, collide_with_objects = false,
		collisionbox = {-0.25, -0.5, -0.25, 0.25, 0.5, 0.25},
		selectionbox = {-0.5, -1, -0.5, 0.5, 1, 0.5, rotate = true},
		pointable = true, visual = "mesh", mesh = "entity.glb",
		visual_size = {x = 1, y = 2, z = 3},
		textures = {"e1.png", "e2.png"}, colors = {"#010203", "red"},
		use_texture_alpha = true,
		spritediv = {x = 4, y = 5}, initial_sprite_basepos = {x = 1, y = 2},
		is_visible = true, makes_footstep_sound = true,
		automatic_rotate = 0.5, stepheight = 0.6,
		automatic_face_movement_dir = 45.0,
		automatic_face_movement_max_rotation_per_sec = 90,
		backface_culling = false, glow = -3,
		nametag = "Näme", nametag_color = "#11223344", nametag_bgcolor = "#55667788",
		nametag_fontsize = 21, nametag_scale_z = true,
		infotext = "info", static_save = false,
		damage_texture_modifier = "^[brighten", shaded = false, show_on_minimap = true,
		node = {name = "proto:full", param1 = 1, param2 = 2},
	},
})
core.register_entity("proto:child", {
	initial_properties = {visual = "cube", static_save = false, nametag_bgcolor = false},
})

local function range(a, b, bias) return {min = a, max = b, bias = bias} end
local V = vector.new

local function send_everything(player)
	local name = player:get_player_name()

	local id = player:hud_add({
		type = "image", position = {x = 0.25, y = 0.75}, name = "hud", scale = {x = 2, y = 3},
		text = "hud.png", number = 0x123456, item = 7, direction = 2, alignment = {x = -1, y = 1},
		offset = {x = 10, y = -20}, world_pos = {x = 1, y = 2, z = 3}, size = {x = 30, y = 40},
		z_index = -100, text2 = "text2", style = 5, hideable = false,
	})
	for _, change in ipairs({
		{"position", {x = 0.5, y = 0.125}}, {"name", "new"}, {"scale", {x = 4, y = 5}},
		{"text", "t"}, {"number", 99}, {"item", 98}, {"direction", 1},
		{"alignment", {x = 1, y = 0}}, {"offset", {x = 1, y = 2}},
		{"world_pos", {x = 4, y = 5, z = 6}}, {"size", {x = 7, y = 8}}, {"z_index", -7},
		{"text2", "u"}, {"style", 3}, {"hideable", true},
	}) do
		player:hud_change(id, change[1], change[2])
	end
	player:hud_remove(id)
	player:hud_set_flags({minimap = false, crosshair = true})
	player:hud_set_hotbar_itemcount(9)
	player:hud_set_hotbar_image("bar.png")
	player:hud_set_hotbar_selected_image("sel.png")

	player:set_sky({
		type = "regular", base_color = "#0A0B0C", clouds = false, body_orbit_tilt = -30,
		sky_color = {day_sky = "#000001", day_horizon = "#000002", dawn_sky = "#000003",
			dawn_horizon = "#000004", night_sky = "#000005", night_horizon = "#000006",
			indoors = "#000007", fog_sun_tint = "#000008", fog_moon_tint = "#000009",
			fog_tint_type = "custom"},
		fog = {fog_distance = 88, fog_start = 0.5, fog_color = "#01020304"},
	})
	player:set_sky({type = "skybox", textures = {"1.png", "2.png", "3.png", "4.png", "5.png", "6.png"},
		body_orbit_tilt = 0, auto_dim_skybox = false})
	player:set_sun({visible = false, texture = "sun.png", tonemap = "suntone.png",
		sunrise = "rise.png", sunrise_visible = false, scale = 2})
	player:set_moon({visible = false, texture = "moon.png", tonemap = "moontone.png", scale = 3})
	player:set_stars({visible = false, count = 500, star_color = "#0A0B0C0D", scale = 0.5,
		day_opacity = 0.25, star_seed = 1234567})
	player:set_clouds({density = 0.25, color = "#01020304", ambient = "#050607", height = 150,
		thickness = 8, speed = {x = 1, z = -2}, shadow = "#080909"})
	player:set_lighting({
		saturation = 0.5, shadows = {intensity = 0.25, tint = "#0A0B0C", direction = V(0, 1, 0)},
		exposure = {luminance_min = -4, luminance_max = -2, exposure_correction = 1.5,
			speed_dark_bright = 2, speed_bright_dark = 3, center_weight_power = 4},
		volumetric_light = {strength = 0.125},
		bloom = {intensity = 0.75, strength_factor = 2, radius = 3},
	})
	player:override_day_night_ratio(0.5)
	player:override_day_night_ratio(nil)
	player:set_local_animation({x = 0, y = 79}, {x = 168, y = 187}, {x = 189, y = 198},
		{x = 200, y = 219}, 30)
	player:set_eye_offset(V(1, 2, 3), V(4, 5, 6), V(-1, 7, 8))
	player:set_fov(1.5, true, 0.25)
	player:set_camera({mode = "third"})
	player:set_minimap_modes({{type = "off"}, {type = "surface", size = 256},
		{type = "texture", label = "Map", size = 100, texture = "map.png", scale = 4}}, 1)
	player:set_formspec_prepend("prepend[]")
	player:set_inventory_formspec("size[8,9]")
	core.show_formspec(name, "proto:form", "size[1,2]")
	player:set_hp(17)
	player:set_breath(6)
	player:add_velocity(V(0.5, 0, 0))
	player:add_pos(V(0, 0.5, 0))
	player:set_physics_override({
		speed = 1.5, jump = 1.25, gravity = 0.5, sneak = false, sneak_glitch = true, new_move = false,
		speed_climb = 2, speed_crouch = 3, liquid_fluidity = 4, liquid_fluidity_smooth = 5,
		liquid_sink = 6, acceleration_default = 7, acceleration_air = 8, speed_fast = 9,
		acceleration_fast = 10, speed_walk = 11,
	})

	local handle = core.sound_play({name = "snd", gain = 0.5, pitch = 1.5, fade = 0.25},
		{to_player = name, pos = V(1, 2, 3), loop = true, start_time = 0.75, gain = 0.5})
	core.sound_fade(handle, 0.5, 0.125)
	core.sound_stop(handle)
	core.sound_play("once", {to_player = name}, true)

	core.add_particle({
		playername = name, pos = V(1, 2, 3), velocity = V(4, 5, 6), acceleration = V(7, 8, 9),
		expirationtime = 2.5, size = 3, collisiondetection = true, collision_removal = true,
		object_collision = true, vertical = true, glow = 5, drag = V(0.25, 0.5, 0.75),
		jitter = range(V(-1, -2, -3), V(1, 2, 3), 0.5), bounce = range(0.25, 0.5, 1),
		node = {name = "proto:full", param2 = 3}, node_tile = 2,
		texture = {name = "p.png", alpha = 0.5, scale = 2, blend = "add"},
		animation = {type = "vertical_frames", aspect_w = 16, aspect_h = 16, length = 1},
	})
	core.add_particlespawner({
		playername = name, amount = 50, time = 4,
		minpos = V(1, 2, 3), maxpos = V(4, 5, 6), minvel = V(0, 1, 0), maxvel = V(0, 2, 0),
		minacc = V(0, -1, 0), maxacc = V(0, -2, 0), minexptime = 1, maxexptime = 2,
		minsize = 3, maxsize = 4, texture = "old.png", collisiondetection = true,
	})
	local spawner = core.add_particlespawner({
		playername = name, amount = 60, time = 0,
		pos = range(V(1, 1, 1), V(2, 2, 2), 0.5),
		vel_tween = {style = "pulse", reps = 3, start = 0.5, V(1, 0, 0), range(V(2, 0, 0), V(3, 0, 0))},
		exptime = 3, size = range(1, 2),
		drag = V(1, 2, 3), jitter = V(0.5, 0.5, 0.5), bounce = 0.5,
		radius = range(V(1, 1, 1), V(2, 2, 2)),
		attract = {kind = "line", strength = range(1, 2), origin = V(7, 8, 9), direction = V(0, 1, 0),
			die_on_contact = false},
		texture = {name = "new.png", alpha_tween = {1, 0}, blend = "screen",
			animation = {type = "sheet_2d", frames_w = 2, frames_h = 3, frame_length = 0.5}},
		texpool = {"pool1.png", {name = "pool2.png", scale = 3, blend = "sub",
			animation = {type = "vertical_frames", aspect_w = 4, aspect_h = 5, length = 6}}},
	})
	core.delete_particlespawner(spawner, name)

	local inv = player:get_inventory()
	inv:set_size("main", 9)
	inv:set_width("main", 3)
	inv:set_stack("main", 1, "proto:full 5")
	local tool = ItemStack("proto:tool 1 1234")
	local meta = tool:get_meta()
	meta:set_string("description", 'Ünïcode "quoted"\nline')
	meta:set_tool_capabilities({full_punch_interval = 0.5, max_drop_level = 1,
		groupcaps = {snappy = {times = {[2] = 0.75}, uses = 5, maxlevel = 2}}, damage_groups = {fleshy = 9}})
	meta:set_wear_bar_params({blend = "constant", color_stops = {[0.25] = "blue"}})
	inv:set_stack("main", 9, tool)
	local det = core.create_detached_inventory("proto_det", {}, name)
	det:set_size("d", 2)
	det:set_stack("d", 2, "proto:animated 3")
	core.create_detached_inventory("proto_gone", {}, name):set_size("x", 1)
	core.after(0.3, function() core.remove_detached_inventory("proto_gone") end)

	local pos = V(3, 5, -2)
	core.set_node(pos, {name = "proto:full", param2 = 33})
	core.swap_node(pos, {name = "proto:full", param2 = 34})
	core.set_node(pos + V(1, 0, 0), {name = "proto:connected"})
	core.remove_node(pos + V(1, 0, 0))
	core.after(0.5, function()
		local m = core.get_meta(pos)
		m:set_string("infotext", "changed")
		m:set_string("secret", "hidden")
		m:mark_as_private("secret")
		m:get_inventory():set_size("box", 2)
		m:get_inventory():set_stack("box", 1, "proto:animated 8")
	end)

	-- Single nodes are only sent to clients that already have the block.
	core.after(1.8, function()
		local p = V(5, 6, -3)
		core.set_node(p, {name = "proto:full", param2 = 35})
		core.swap_node(p, {name = "proto:connected"})
		core.remove_node(p)
	end)

	local obj = core.add_entity(V(2, 6, 2), "proto:entity")
	obj:set_armor_groups({fleshy = 100, immortal = 1})
	obj:set_animation({x = 1, y = 20}, 25, 0.5, false)
	obj:set_bone_override("Head", {
		position = {vec = V(1, 2, 3), interpolation = 0.25, absolute = true},
		rotation = {vec = V(math.pi / 2, 0, 0), interpolation = 0.5},
		scale = {vec = V(2, 2, 2), interpolation = 0.75, absolute = false},
	})
	local child = core.add_entity(V(2, 6, 2), "proto:child")
	child:set_attach(obj, "Arm", V(1, 0, 0), V(0, 90, 0), true)
	core.after(0.6, function()
		obj:set_animation_frame_speed(12)
		obj:set_texture_mod("^mod.png")
		obj:set_sprite({x = 2, y = 3}, 4, 0.5, true)
		obj:set_velocity(V(1, 0, 0))
		obj:set_acceleration(V(0, -1, 0))
		obj:set_rotation(V(0, 1, 0))
		if obj.play_animation then
			obj:play_animation("walk", {min_frame = 2, max_frame = 9, blend = 0.5, priority = 4, loop = true})
		end
	end)
	core.after(1.2, function()
		if obj.stop_animation then obj:stop_animation("walk") end
	end)
	core.after(1, function() obj:punch(player, 1, {damage_groups = {fleshy = 2}}) end)
	core.after(1.5, function() child:remove() end)

	core.dynamic_add_media({filename = name .. ".png", filedata = "dynamic data", to_player = name,
		ephemeral = true}, function() core.chat_send_player(name, "media done") end)
	core.chat_send_player(name, "héllo 🦀")
end

local channel = core.mod_channel_join("proto")
core.register_on_modchannel_message(function(ch, sender, message)
	core.chat_send_all("modchannel " .. S({ch, sender, message}))
	channel:send_all("back")
end)
core.register_on_joinplayer(function(player)
	local name = player:get_player_name()
	local info = core.get_player_information(name)
	core.chat_send_player(name, "info " .. S({info.lang_code, info.protocol_version, info.version_string}))
	core.after(0.5, function() send_everything(core.get_player_by_name(name)) end)
end)
core.register_on_newplayer(function(player) player:set_pos({x = 0, y = 10, z = 0}) end)

core.register_on_chat_message(function(name, message)
	local player = core.get_player_by_name(name)
	if message == "state" then
		local c = player:get_player_control()
		local p, v = player:get_pos(), player:get_velocity()
		core.chat_send_player(name, "state " .. S({
			{p.x, p.y, p.z}, {v.x, v.y, v.z}, player:get_look_horizontal(), player:get_look_vertical(),
			c.up, c.jump, c.sneak, c.zoom, c.movement_x, c.movement_y,
			player:get_wield_index(), player:get_hp(),
		}))
		-- Travels on another channel than the chat message, so it may come later.
		core.after(0.3, function()
			local w = core.get_player_window_information(name)
			core.chat_send_player(name, "window " .. S({w.size.x, w.size.y, w.real_gui_scaling,
				w.real_hud_scaling, w.max_formspec_size.x, w.max_formspec_size.y, w.touch_controls}))
		end)
	elseif message == "bye" then
		core.kick_player(name, "bye bye", true)
	else
		core.chat_send_player(name, "chat " .. S(message))
	end
	return true
end)
core.register_on_player_receive_fields(function(player, form, fields)
	core.chat_send_player(player:get_player_name(), "fields " .. S({form, fields.a, fields.b}))
end)
core.register_on_player_inventory_action(function(player, action, inv, info)
	core.chat_send_player(player:get_player_name(), "inventory " .. S({action, info.from_list,
		info.from_index, info.to_list, info.to_index, info.count, info.index}))
end)
core.register_on_punchnode(function(pos, node, puncher, pointed)
	core.chat_send_player(puncher:get_player_name(), "punch " .. S({pos.x, pos.y, pos.z, pointed.above.y}))
end)
