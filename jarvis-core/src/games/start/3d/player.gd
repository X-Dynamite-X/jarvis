class_name Player
extends CharacterBody3D
## Walks and jumps.

const SPEED := 6.0
const JUMP := 7.0
const GRAVITY := 18.0


func _ready() -> void:
	var collision := CollisionShape3D.new()
	collision.shape = CapsuleShape3D.new()
	add_child(collision)
	var material := StandardMaterial3D.new()
	material.albedo_color = Color("ef476f")
	var body := MeshInstance3D.new()
	body.mesh = CapsuleMesh.new()
	body.material_override = material
	add_child(body)


func _physics_process(delta: float) -> void:
	var way := Input.get_vector("move_left", "move_right", "move_up", "move_down")
	velocity.x = way.x * SPEED
	velocity.z = way.y * SPEED
	if is_on_floor():
		if Input.is_action_just_pressed("jump"):
			velocity.y = JUMP
	else:
		velocity.y -= GRAVITY * delta
	move_and_slide()
