"""Runs under the system Python (PyGObject lives there), speaks JSON on stdin/stdout.

Never imported by Jarvis. Requests: {"op": "list"|"run", ...}. Password fields are
never read and never typed into.
"""

import json
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

MAX_NODES = 4000
MAX_DEPTH = 40
USEFUL = {
    "push button", "button", "toggle button", "check box", "radio button", "menu item", "menu",
    "check menu item", "radio menu item", "link", "entry", "text", "password text", "combo box",
    "list item", "page tab", "slider", "spin button", "tree item", "table cell", "document web",
    "paragraph", "heading", "label", "switch", "icon",
}  # fmt: skip
# What "press" means, in order of preference. The first action of an element can be
# anything: of a file in a list it is "expand or contract".
PRESSES = ["click", "press", "activate", "toggle", "jump", "open", "dodefault", "showmenu"]
DIALOGS = {"dialog", "alert", "file chooser"}
DIALOG_WORDS = {"label", "static", "paragraph", "heading"}
EDITABLE = {"entry", "text", "paragraph", "document web", "spin button", "combo box"}


def apps():
    desktop = Atspi.get_desktop(0)
    for index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(index)
        if app is not None and app.get_name() != "mutter-x11-frames":
            yield app


def states(node):
    return node.get_state_set()


def box(node):
    area = node.get_component_iface().get_extents(Atspi.CoordType.SCREEN)
    return [area.x, area.y, area.width, area.height]


def dialog_text(dialog):
    """The title of a dialog and what it says, for judging its buttons."""
    said, seen = [(dialog.get_name() or "").strip()], 0
    waiting = [] if dialog.get_role_name() == "file chooser" else [dialog]
    while waiting and seen < 80:
        node = waiting.pop(0)
        seen += 1
        try:
            if node is not dialog and node.get_role_name() in DIALOG_WORDS:
                text = node.get_text_iface()
                said.append((node.get_name() or (text and text.get_text(0, 300)) or "").strip())
            waiting += [node.get_child_at_index(i) for i in range(min(node.get_child_count(), 40))]
        except Exception:
            continue
        waiting = [n for n in waiting if n is not None]
    return " ".join(" ".join(dict.fromkeys(said)).split())[:300]


def dialog_of(node):
    """What the dialog around an element says ("" when it is in none)."""
    for _ in range(MAX_DEPTH):
        node = node.get_parent()
        if node is None:
            return ""
        if node.get_role_name() in DIALOGS:
            return dialog_text(node)
    return ""


def press_action(iface):
    """The index of the action that presses, or None."""
    names = [(iface.get_action_name(i) or "").lower() for i in range(iface.get_n_actions())]
    for wanted in PRESSES:
        if wanted in names:
            return names.index(wanted)
    return 0 if len(names) == 1 else None


def walk(node, path, depth, out, limit, boxes=False, dialog=""):
    if len(out) >= limit or depth > MAX_DEPTH or walk.seen > MAX_NODES:
        return
    walk.seen += 1
    try:
        role = node.get_role_name()
        name = (node.get_name() or "").strip()
        st = states(node)
        showing = st.contains(Atspi.StateType.SHOWING)
        count = min(node.get_child_count(), 300)
    except Exception:
        return
    if depth > 1 and not showing:
        return
    if role in DIALOGS:
        dialog = dialog_text(node)
    if role in USEFUL and (name or role in EDITABLE or role == "password text"):
        item = {
            "id": "/".join(map(str, path)),
            "role": role,
            "name": name[:120],
            "enabled": st.contains(Atspi.StateType.SENSITIVE),
        }
        if st.contains(Atspi.StateType.CHECKED):
            item["checked"] = True
        if st.contains(Atspi.StateType.FOCUSED):
            item["focused"] = True
        if dialog:
            item["dialog"] = dialog
        if boxes:
            try:
                item["box"] = box(node)
            except Exception:
                pass
        out.append(item)
    for index in range(count):
        try:
            child = node.get_child_at_index(index)
        except Exception:
            continue
        if child is not None:
            walk(child, [*path, index], depth + 1, out, limit, boxes, dialog)


walk.seen = 0


def active_app():
    for app in apps():
        for index in range(app.get_child_count()):
            window = app.get_child_at_index(index)
            if window is not None and states(window).contains(Atspi.StateType.ACTIVE):
                return app
    return None


def find_app(name):
    if not name:
        return active_app()
    wanted = name.casefold()
    for app in apps():
        if wanted == app.get_name().casefold():
            return app
    for app in apps():
        if wanted in app.get_name().casefold():
            return app
    return None


def resolve(app, ident):
    node = app
    for part in ident.split("/"):
        node = node.get_child_at_index(int(part))
        if node is None:
            raise LookupError("the element is gone; list again")
    return node


def do_list(request):
    app = find_app(request.get("app", ""))
    if app is None:
        return {"apps": [a.get_name() for a in apps()], "error": "app not found"}
    out = []
    walk(app, [], 0, out, int(request.get("limit", 150)), request.get("boxes", False))
    wanted = request.get("query", "").casefold()
    if wanted:
        out = [i for i in out if wanted in i["name"].casefold() or wanted in i["role"]]
    for item in out:
        item["id"] = item["id"].lstrip("/")
    return {"app": app.get_name(), "elements": out}


def do_run(request):
    app = find_app(request.get("app", ""))
    if app is None:
        return {"error": "app not found"}
    node = resolve(app, request["id"])
    role, name = node.get_role_name(), (node.get_name() or "").strip()
    # The tree may have changed since it was listed: act only on the same element.
    if request.get("name", name)[:120] != name[:120] or request.get("role", role) != role:
        return {"error": f"the element changed (now {role} {name!r}); list again"}
    action = request["action"]
    if role == "password text":
        return {"error": "password fields are off limits"}
    if action == "focus":
        ok = node.get_component_iface().grab_focus()
    elif action == "set_text":
        editable = node.get_editable_text_iface()
        if editable is None:
            return {"error": f"{role} is not editable"}
        ok = editable.set_text_contents(request.get("text", ""))
    elif action == "read":
        text = node.get_text_iface()
        value = text.get_text(0, min(text.get_character_count(), 4000)) if text else name
        return {"ok": True, "text": value}
    elif action == "press":
        iface = node.get_action_iface()
        if iface is None or iface.get_n_actions() == 0:
            return {"error": f"{role} {name!r} has no action"}
        index = press_action(iface)
        if index is None:
            return {"error": f"{role} {name!r} cannot be pressed"}
        # An OK button means what its dialog asks: whoever pressed it must have read that.
        dialog = dialog_of(node) if role.endswith("button") else ""
        if dialog and request.get("dialog", "") != dialog:
            return {"dialog": dialog}
        ok = iface.do_action(index)
    else:
        return {"error": f"unknown action {action}"}
    return {"ok": bool(ok), "role": role, "name": name}


def main():
    request = json.load(sys.stdin)
    try:
        if request["op"] == "apps":
            result = {"apps": [a.get_name() for a in apps()]}
        else:
            result = do_list(request) if request["op"] == "list" else do_run(request)
    except Exception as exc:
        result = {"error": f"{type(exc).__name__}: {exc}"}
    json.dump(result, sys.stdout, ensure_ascii=False)


main()
