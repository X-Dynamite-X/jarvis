extends Node3D
## Builds the level in code: light, camera, floor, gems, the player and the score.

const GEMS: Array[Vector3] = [Vector3(5, 0.8, -4), Vector3(-6, 0.8, -6), Vector3(0, 0.8, -10)]

var score := 0
var label := Label.new()
var player := Player.new()
var camera := Camera3D.new()


func _ready() -> void:
	add_light()
	add_floor(Vector3(30, 1, 30))
	for place in GEMS:
		add_gem(place)
	player.position = Vector3(0, 1, 2)
	add_child(player)
	add_child(camera)
	follow()
	label.position = Vector2(24, 16)
	label.add_theme_font_size_override("font_size", 28)
	add_child(label)
	show_score()


func _process(_delta: float) -> void:
	follow()
	if Input.is_action_just_pressed("restart") or player.position.y < -10:
		get_tree().reload_current_scene()


func follow() -> void:
	camera.position = player.position + Vector3(0, 7, 9)
	camera.look_at(player.position)


func add_light() -> void:
	var sun := DirectionalLight3D.new()
	sun.rotation_degrees = Vector3(-55, 35, 0)
	sun.light_energy = 0.7
	sun.shadow_enabled = true
	add_child(sun)
	var world := WorldEnvironment.new()
	world.environment = Environment.new()
	world.environment.background_mode = Environment.BG_COLOR
	world.environment.background_color = Color("9fd3f5")
	world.environment.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
	world.environment.ambient_light_color = Color.WHITE
	world.environment.ambient_light_energy = 0.3
	add_child(world)


func add_floor(size: Vector3) -> void:
	var body := StaticBody3D.new()
	body.position.y = -size.y / 2
	var shape := BoxShape3D.new()
	shape.size = size
	var collision := CollisionShape3D.new()
	collision.shape = shape
	body.add_child(collision)
	var mesh := BoxMesh.new()
	mesh.size = size
	body.add_child(model(mesh, Color("6aa86f")))
	add_child(body)


func add_gem(place: Vector3) -> void:
	var gem := Area3D.new()
	gem.position = place
	var collision := CollisionShape3D.new()
	collision.shape = SphereShape3D.new()
	gem.add_child(collision)
	var mesh := SphereMesh.new()
	mesh.radius = 0.4
	mesh.height = 0.8
	gem.add_child(model(mesh, Color("ffd166")))
	gem.body_entered.connect(func(body: Node3D) -> void:
		if body != player:
			return
		gem.queue_free()
		score += 1
		show_score())
	add_child(gem)


func show_score() -> void:
	label.text = "You win! R to play again" if score == GEMS.size() else "Gems: %d / %d" % [score, GEMS.size()]


static func model(mesh: Mesh, color: Color) -> MeshInstance3D:
	var material := StandardMaterial3D.new()
	material.albedo_color = color
	var node := MeshInstance3D.new()
	node.mesh = mesh
	node.material_override = material
	return node
