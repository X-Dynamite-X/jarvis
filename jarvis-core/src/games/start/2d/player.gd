class_name Player
extends CharacterBody2D
## Runs and jumps.

const SPEED := 320.0
const JUMP := 620.0
const GRAVITY := 1500.0
const SIZE := Vector2(36, 52)


func _ready() -> void:
	var shape := RectangleShape2D.new()
	shape.size = SIZE
	var collision := CollisionShape2D.new()
	collision.shape = shape
	add_child(collision)


func _draw() -> void:
	draw_rect(Rect2(-SIZE / 2, SIZE), Color("ef476f"))
	draw_circle(Vector2(8, -12), 4, Color.WHITE)


func _physics_process(delta: float) -> void:
	velocity.x = Input.get_axis("move_left", "move_right") * SPEED
	if is_on_floor():
		if Input.is_action_just_pressed("jump"):
			velocity.y = -JUMP
	else:
		velocity.y += GRAVITY * delta
	move_and_slide()
	position.x = clampf(position.x, SIZE.x / 2, get_viewport_rect().size.x - SIZE.x / 2)
