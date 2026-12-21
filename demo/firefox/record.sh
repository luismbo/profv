#!/bin/sh
# Records demo/firefox.json.gz: Firefox running the Firefox Profiler's
# examples, which a page clicks through, with Firefox's own profiler.
#
# Needs a checkout of the Firefox Profiler, for its examples and its
# profiler-cli, which processes the recording and names Firefox's code
# with Mozilla's symbol server, and Node. It downloads Mozilla's Firefox,
# whose code that server knows, into a temporary folder.
#
#     demo/firefox/record.sh [PROFILER-CHECKOUT]
set -eu
here=$(cd "$(dirname "$0")" && pwd)
profiler=$(cd "${1:-$here/../../../profiler}" && pwd)
out=$here/../firefox.json.gz
work=$(mktemp -d)
server=
trap 'kill $server 2>/dev/null; rm -rf "$work"' EXIT

curl -sSL -o "$work/firefox.tar.xz" \
    "https://download.mozilla.org/?product=firefox-latest-ssl&os=linux64&lang=en-US"
tar xf "$work/firefox.tar.xz" -C "$work"
firefox=$work/firefox

python3 -I "$here/server.py" "$profiler/examples" "$here" 8765 &
server=$!

# A new browser profile, which doesn't ask anything on its first run.
mkdir "$work/home"
cat > "$work/home/user.js" <<'PREFS'
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("app.update.disabledForTesting", true);
user_pref("browser.newtabpage.enabled", false);
user_pref("network.captive-portal-service.enabled", false);
user_pref("browser.safebrowsing.update.enabled", false);
PREFS
MOZ_REMOTE_ALLOW_SYSTEM_ACCESS=1 "$firefox/firefox" --headless --marionette \
    --no-remote --profile "$work/home" --window-size 1280,1000 about:blank \
    > "$work/firefox.log" 2>&1 &
# Names under .localhost are of this computer.
python3 -I "$here/drive.py" http://examples.localhost:8765/ "$work/raw.json" 9
while pgrep -f "$firefox/" > /dev/null; do sleep 1; done

export PROFILER_CLI_SESSION_DIR="$work/sessions" PROFILER_CLI_LOAD_TIMEOUT_MS=600000
cli="node $profiler/profiler-cli/dist/profiler-cli.js"
$cli load "$work/raw.json" > /dev/null
$cli profile save "$work/processed.json.gz" > /dev/null
$cli stop --all > /dev/null
python3 -I "$here/trim.py" "$work/processed.json.gz" "$out" "$firefox"
