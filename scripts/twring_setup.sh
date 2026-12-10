#!/usr/bin/env bash
# Link Jarvis to the Twring phone app: you call Jarvis from your phone, and Jarvis rings you.
#
#   1. In the Twring app: Add agent → On my computer → Other ways to connect → copy the code.
#   2. Run:  scripts/twring_setup.sh ABCD-EFGH
#
# Installs the Twring connector as a background service (systemd --user) that dials out to
# Twring; nothing on this computer is opened to the internet. Jarvis itself must be running
# (`jarvis serve`) to answer calls.
# Options (env): TWRING_SERVER=https://your-own-twring  (default: Twring's own service)
#                TWRING_CONNECTOR=/path/twring-connect.mjs (default below)
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CODE="${1:-}"
CONNECTOR="${TWRING_CONNECTOR:-$HOME/.local/share/jarvis/twring/twring-connect.mjs}"
SERVER="${TWRING_SERVER:-}"
SITE="${SERVER:-https://twring.com}"

command -v node >/dev/null || { echo "Node.js 20+ مطلوب: sudo apt install nodejs"; exit 1; }
NODE_MAJOR="$(node -p 'process.versions.node.split(".")[0]')"
(( NODE_MAJOR >= 20 )) || { echo "Node.js 20+ مطلوب (الموجود: $(node -v))"; exit 1; }

mkdir -p "$(dirname "$CONNECTOR")"
if [[ ! -f "$CONNECTOR" || "${TWRING_UPDATE:-}" == "1" ]]; then
  echo "تنزيل Twring connector من $SITE …"
  curl -fsSL "$SITE/downloads/twring-connect.mjs" -o "$CONNECTOR.part"
  mv "$CONNECTOR.part" "$CONNECTOR"
fi

ARGS=(setup --cwd "$PROJECT_DIR")
# Already offered: the connector re-adds saved agents itself, and a second --command would
# give two agents the id "custom", which the server refuses ("pairing details are not valid").
PAIRING="${XDG_CONFIG_HOME:-$HOME/.config}/cord-connect/config.json"
if ! grep -q "twring_turn.py" "$PAIRING" 2>/dev/null; then
  ARGS+=(--command "python3 $PROJECT_DIR/scripts/twring_turn.py" --command-label "Jarvis")
fi
[[ -n "$CODE" ]] && ARGS+=(--code "$CODE")
[[ -n "$SERVER" ]] && ARGS+=(--server "$SERVER")

cd "$PROJECT_DIR"
node "$CONNECTOR" "${ARGS[@]}"

echo
echo "تم. Jarvis يظهر في تطبيق Twring تحت \"On my computer\"."
echo "اختبار الرنين:  node $CONNECTOR ring \"Jarvis is connected to your phone.\""
