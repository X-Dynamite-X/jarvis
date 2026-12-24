extends Node2D
## Builds the level in code: platforms, coins, the player and the score.

const PLATFORMS: Array[Rect2] = [
	Rect2(0, 600, 1152, 48),
	Rect2(220, 470, 200, 24),
	Rect2(520, 360, 200, 24),
	Rect2(820, 250, 200, 24),
]
const COINS: Array[Vector2] = [Vector2(320, 430), Vector2(620, 320), Vector2(920, 210)]

var score := 0
var label := Label.new()


func _ready() -> void:
	RenderingServer.set_default_clear_color(Color("1b2440"))
	for rect in PLATFORMS:
		add_platform(rect)
	for place in COINS:
		add_coin(place)
	var player := Player.new()
	player.position = Vector2(100, 540)
	add_child(player)
	label.position = Vector2(24, 16)
	label.add_theme_font_size_override("font_size", 28)
	add_child(label)
	show_score()


func _process(_delta: float) -> void:
	if Input.is_action_just_pressed("restart"):
		get_tree().reload_current_scene()


func add_platform(rect: Rect2) -> void:
	var body := StaticBody2D.new()
	body.position = rect.get_center()
	body.add_child(box_shape(rect.size))
	body.add_child(box(rect.size, Color("4f7d5c")))
	add_child(body)


func add_coin(place: Vector2) -> void:
	var coin := Area2D.new()
	coin.position = place
	coin.add_child(box_shape(Vector2(28, 28)))
	coin.add_child(box(Vector2(22, 22), Color("ffd166")))
	coin.body_entered.connect(func(_body: Node2D) -> void:
		coin.queue_free()
		score += 1
		show_score())
	add_child(coin)


func show_score() -> void:
	label.text = "You win! R to play again" if score == COINS.size() else "Coins: %d / %d" % [score, COINS.size()]


static func box_shape(size: Vector2) -> CollisionShape2D:
	var shape := RectangleShape2D.new()
	shape.size = size
	var node := CollisionShape2D.new()
	node.shape = shape
	return node


static func box(size: Vector2, color: Color) -> Polygon2D:
	var half := size / 2
	var node := Polygon2D.new()
	node.polygon = PackedVector2Array([-half, Vector2(half.x, -half.y), half, Vector2(-half.x, half.y)])
	node.color = color
	return node
