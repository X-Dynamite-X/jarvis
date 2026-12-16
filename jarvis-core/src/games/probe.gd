extends SceneTree
## Plays a game for Jarvis: opens its main scene, presses each of its keys in turn and takes
## pictures. Arguments after "--": the folder for the pictures, and the seconds to play.

const MOMENTS := 3

var pressed := PackedStringArray()


func _initialize() -> void:
	play()


func play() -> void:
	var args := OS.get_cmdline_user_args()
	var frames := int(float(args[1]) * 30.0)
	await process_frame
	load_scripts("res://")
	var scene: String = ProjectSettings.get_setting("application/run/main_scene", "")
	if change_scene_to_file(scene) != OK:
		printerr("ERROR: the main scene (application/run/main_scene in res://project.godot) cannot be opened: ", scene)
		quit(1)
		return
	await wait(20)
	var pictures: Array[PackedByteArray] = [take(args[0], 0)]
	var events := keys()
	var each := maxi(6, int(frames / maxf(1.0, events.size())))
	var begun := Engine.get_process_frames()
	for moment in range(1, MOMENTS):
		while Engine.get_process_frames() - begun < frames * moment / (MOMENTS - 1):
			if events.is_empty():
				await process_frame
				continue
			var event: InputEvent = events.pop_front()
			events.push_back(event)
			send(event, true)
			await wait(each - 2)
			# The picture is of the game being played, not of it at rest.
			if Engine.get_process_frames() - begun >= frames * moment / (MOMENTS - 1):
				pictures.append(take(args[0], moment))
			send(event, false)
			await wait(2)
		if pictures.size() <= moment:
			pictures.append(take(args[0], moment))
	var moved := pictures.any(func(p: PackedByteArray) -> bool: return p != pictures[0])
	print("JARVIS ", JSON.stringify({"moved": moved, "keys": pressed, "nodes": get_node_count()}))
	quit()


## Also the scripts no scene uses yet: the engine tells what is wrong in them.
func load_scripts(folder: String) -> void:
	for file in DirAccess.get_files_at(folder):
		if file.ends_with(".gd"):
			load(folder.path_join(file))
	for inner in DirAccess.get_directories_at(folder):
		if not inner.begins_with("."):
			load_scripts(folder.path_join(inner))


func wait(frames: int) -> void:
	for i in frames:
		await process_frame


## One key or button of every action the game made; the engine's own only when there are none.
func keys() -> Array[InputEvent]:
	var own: Array[InputEvent] = []
	var general: Array[InputEvent] = []
	for action in InputMap.get_actions():
		var events := InputMap.action_get_events(action)
		if events.is_empty() or action in [&"restart", &"pause", &"quit", &"exit"]:
			continue
		if action in [&"ui_left", &"ui_right", &"ui_up", &"ui_down", &"ui_accept"]:
			general.append(events[0])
		elif not action.begins_with("ui_") and not action.begins_with("spatial_editor"):
			own.append(events[0])
			pressed.append(action)
	return general if own.is_empty() else own


func send(event: InputEvent, down: bool) -> void:
	event = event.duplicate()
	if "pressed" in event:
		event.pressed = down
	if event is InputEventMouseButton:
		event.position = root.get_visible_rect().size / 2
	Input.parse_input_event(event)


func take(folder: String, moment: int) -> PackedByteArray:
	var image := root.get_texture().get_image()
	image.save_png("%s/%d.png" % [folder, moment])
	return image.get_data()
