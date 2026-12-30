#!/usr/bin/env bash
# Copyright (c) 2026 Henrik Widlund
# SPDX-License-Identifier: MPL-2.0
#
# Guided manual test with a real Remote and receiver.
#
# This script covers only what needs a real Remote: the driver is found with mDNS, the setup
# pages (also with a `.local` host name), the entities on the Remote, the pages of the remote entity
# and a held button, the sleep and wake of the Remote, press-and-hold (UC_PRESS_AND_HOLD=1, not with the driver installed on
# the Remote), whether the Remote takes a changed feature of the media player without adding the entity
# again and, with the driver installed on the Remote, a log export from the Remote. The
# program tools/remote-sim tests everything else, also the checks that ask the owner a question.
# Run it first.
#
# The script shows one numbered step at a time: what to prepare, what to do and what to watch
# for. Enter runs the step command (if the step has one). You then type what happened. All
# answers are saved to a results file.
#
# The driver runs in one of three ways:
# - script: the script starts the driver as the current user and writes the log to a file.
# - IDE: the driver runs in RustRover (or another IDE). The script asks for the log file.
# - Remote: the driver is installed on the Remote. Its log is in the log export of the Remote.
#
# Usage: tools/manual_test.sh [--release] [steps]
#   --release: build and start the driver of the release profile. Without it: the dev profile. Use
#   it for the last run before a release. It must be the first argument.
#   No steps: run all steps.
#   Steps: numbers and ranges, for example: 2 4-6 8
#   A number with + runs that step and all steps after it, for example: 5+

set -u

# Bash reads a script while it runs, so a change to the file breaks a running test.
# The braces make bash read the whole script first.
{

cd "$(dirname "$0")/.." || exit 1

mkdir -p test-results || exit 1
RESULTS="$PWD/test-results/manual-test-results-$(date +%Y%m%d-%H%M%S).md"
# Arguments of cargo that build the driver, and the folder of its profile in `target`.
BUILD="cargo build"
PROFILE=debug
if [[ "${1:-}" = "--release" ]]; then
    BUILD="cargo build --release"
    PROFILE=release
    shift
fi
BIN="$PWD/target/$PROFILE/uc-intg-denonmarantz"
DRIVER_PID=""
# Value of UC_PRESS_AND_HOLD for the driver that the script starts. Empty: not set, also when the
# caller has set it. Only the press-and-hold step sets it.
PRESS_AND_HOLD=""
SELECTION="$*"
STEP=0
# Debug lines of the driver and the libraries.
DRIVER_LOG_LEVEL="info,uc_intg_denonmarantz=debug,denon_marantz=debug,ucr_integration=debug"
# Texts that many steps use.
RECEIVER_ON="The receiver is on."
LOG_PROBLEMS="recent_log 'WARN|ERROR'"

echo "Where does the driver run?"
echo "  1 + Enter = this script builds and starts it"
echo "  2 + Enter = RustRover or another IDE"
echo "  3 + Enter = installed on the Remote"
read -r -p "Choice: " mode
if [[ "$mode" = "3" ]]; then
    MODE=remote
    CONFIG_DIR="on the Remote"
    LOG=""
elif [[ "$mode" = "2" ]]; then
    MODE=ide
    echo
    echo "In the RustRover run configuration:"
    echo "  - Environment variables: RUST_LOG=$DRIVER_LOG_LEVEL"
    echo "    Do not set UC_PRESS_AND_HOLD. Only the press-and-hold step asks for it."
    echo "  - Logs tab: turn on 'Save console output to file' and choose a file."
    echo "  - The working directory is UC_CONFIG_HOME if it is not set."
    read -r -p "Config folder of the driver (UC_CONFIG_HOME), Enter = $PWD: " CONFIG_DIR
    CONFIG_DIR="${CONFIG_DIR:-$PWD}"
    read -r -p "Log file from 'Save console output to file', Enter = no file: " LOG
else
    MODE=script
    # Same default as the driver in RustRover, so both find the same configuration.
    read -r -p "Config folder of the driver (UC_CONFIG_HOME), Enter = ${UC_CONFIG_HOME:-$PWD}: " CONFIG_DIR
    CONFIG_DIR="${CONFIG_DIR:-${UC_CONFIG_HOME:-$PWD}}"
    LOG="$CONFIG_DIR/driver.log"
    mkdir -p "$CONFIG_DIR"
    # The driver runs as the current user and must be able to write these files.
    for f in "$CONFIG_DIR" "$LOG" "$CONFIG_DIR"/config.json* "$CONFIG_DIR/log_level.json"; do
        if [[ -e "$f" ]] && [[ ! -w "$f" ]]; then
            echo "Cannot write $f. Check its owner (it may be root), fix it and run the script again."
            exit 1
        fi
    done
    touch "$LOG" || exit 1
fi
# check_export uses only lines of the Remote export from this time on (UTC, as in the export).
TEST_START_UTC=$(date -u '+%Y-%m-%d %H:%M:%S')
# recent_log shows only lines written after this point. LOG_HEAD is the first line of the file
# then: another first line means that the file was written again from its start.
LOG_START=0
LOG_HEAD=""
if [[ -n "$LOG" ]] && [[ -f "$LOG" ]]; then
    LOG_START=$(wc -c <"$LOG" | tr -d ' ')
    LOG_HEAD=$(head -n 1 "$LOG")
fi

# True if step $1 is in the selection.
selected() {
    local n="$1" s
    [[ -z "$SELECTION" ]] && return 0
    for s in $SELECTION; do
        case "$s" in
            *+) [[ "$n" -ge "${s%+}" ]] && return 0 ;;
            *-*) [[ "$n" -ge "${s%-*}" ]] && [[ "$n" -le "${s#*-}" ]] && return 0 ;;
            *) [[ "$n" -eq "$s" ]] && return 0 ;;
        esac
    done
    return 1
}

stop_driver() {
    if [[ -n "$DRIVER_PID" ]] && kill -0 "$DRIVER_PID" 2>/dev/null; then
        kill "$DRIVER_PID"
        wait "$DRIVER_PID" 2>/dev/null
        echo "Driver stopped."
    fi
    DRIVER_PID=""
}

start_driver() {
    if [[ "$MODE" = ide ]]; then
        read -r -p "Restart the driver in RustRover now, then press Enter: " _
        return
    fi
    if [[ "$MODE" = remote ]]; then
        return
    fi
    stop_driver
    # A RUST_LOG of the caller is added after the default filter. UC_PRESS_AND_HOLD of the caller
    # is not used: the script sets it.
    UC_CONFIG_HOME="$CONFIG_DIR" RUST_LOG="$DRIVER_LOG_LEVEL${RUST_LOG:+,$RUST_LOG}" \
        UC_PRESS_AND_HOLD="$PRESS_AND_HOLD" "$BIN" </dev/null >>"$LOG" 2>&1 &
    DRIVER_PID=$!
    sleep 1
    if kill -0 "$DRIVER_PID" 2>/dev/null; then
        echo "Driver started (pid $DRIVER_PID). Log: $LOG"
        grep "Listening on" "$LOG" | tail -n 1
    else
        echo "Driver did not start. Last log lines:"
        tail -n 20 "$LOG"
        DRIVER_PID=""
    fi
}


recent_log() {
    # Log lines of the driver from this run.
    if [[ "$MODE" = remote ]]; then
        echo "The driver runs on the Remote. Its log is checked in the step 'Log export from the Remote'."
        return
    fi
    if [[ -z "$LOG" ]] || [[ ! -f "$LOG" ]]; then
        echo "No log file. Look in the RustRover console for lines with: ${1:-any text}"
        return
    fi
    # The IDE can empty the log file at each start of the driver: the file is then read from
    # its start.
    local start=$LOG_START
    if (($(wc -c <"$LOG") < start)) || [[ "$(head -n 1 "$LOG")" != "$LOG_HEAD" ]]; then
        start=0
    fi
    tail -c "+$((start + 1))" "$LOG" | grep -E "${1:-.}" | tail -n "${2:-15}"
}

trap stop_driver EXIT

# Downloads the Remote package of the Build & Release run of HEAD to test-results/remote-package
# and prints the path of the file.
download_package() {
    local commit run
    commit=$(git rev-parse HEAD) || return
    if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
        echo "Note: the working tree has local changes. They are not in the package."
    fi
    if ! run=$(gh run list --workflow build.yml --commit "$commit" --event push --branch main --status success \
        --limit 1 --json databaseId -q '.[0].databaseId // empty'); then
        echo "gh failed. Is it installed and logged in (gh auth status)?"
        return
    fi
    if [[ -z "$run" ]]; then
        echo "No successful Build & Release run for $commit. Push it and wait for the run, or check"
        echo "why it failed: gh run list --workflow build.yml"
        return
    fi
    # The artifact is the file itself, not a zip, and `gh run download` fails on a file that is
    # not a zip. The artifact is named after its file. After a rerun, the list can also hold the
    # expired artifact of the first run: take the newest one that has not expired.
    local id name
    if ! read -r id name < <(gh api "repos/{owner}/{repo}/actions/runs/$run/artifacts" \
        -q '[.artifacts[] | select(.expired | not) | select(.name | endswith("-aarch64.tar.gz"))]
            | max_by(.created_at) // empty | "\(.id) \(.name)"'); then
        echo "No Remote package in run $run. Artifacts are kept for 3 days: run 'gh run rerun $run', wait, try again."
        return
    fi
    rm -rf test-results/remote-package
    mkdir -p test-results/remote-package
    if ! gh api "repos/{owner}/{repo}/actions/artifacts/$id/zip" > "test-results/remote-package/$name"; then
        echo "Download failed."
        return
    fi
    echo "$PWD/test-results/remote-package/$name"
}

# Lists the receivers that announce a web page with mDNS, with their `.local` host names. A
# Denon or Marantz receiver is one of them.
local_names() {
    local names name
    names=$( (dns-sd -B _http._tcp local. & sleep 4; kill $!) 2>/dev/null |
        awk '$2 == "Add" { $1 = $2 = $3 = $4 = $5 = $6 = ""; sub(/^ +/, ""); print }' | sort -u)
    if [[ -z "$names" ]]; then
        echo "No web page found with mDNS. Take the name from the router or the receiver menu and add .local."
        return
    fi
    while IFS= read -r name; do
        (dns-sd -L "$name" _http._tcp local. & sleep 2; kill $!) 2>/dev/null |
            awk -v n="$name" '/can be reached at/ {
                for (i = 1; i <= NF; i++) if ($i == "at") { h = $(i + 1); sub(/\.:[0-9]+$/, "", h); print n ": " h; exit }
            }'
    done <<<"$names"
}

# Counts the driver lines of a log export from the Remote since TEST_START_UTC and shows its
# warnings and errors. An export line has tab-separated columns: time, service, level, text.
# The newest line comes first. The level column is the journal priority: debug lines of the
# driver have INFO and info lines have NOTICE, so debug lines are found by debug messages.
check_export() {
    local file lines
    read -r -p "Path of the exported log file (unpack a .zip or .gz first), then Enter. Enter alone = no file: " file
    # Accept ~, quotes and the backslashes of a file dragged into the terminal.
    file="${file#[\"\']}"
    file="${file%[\"\']}"
    file="${file//\\/}"
    file="${file/#\~/$HOME}"
    if [[ ! -f "$file" ]]; then
        echo "No file at '$file'"
        return
    fi
    lines=$(awk -F'\t' -v t="$TEST_START_UTC" '$2 == "custom-intg-denonavr_rs" && $1 >= t' "$file")
    echo "Driver lines since $TEST_START_UTC UTC: $(grep -c . <<<"$lines")"
    echo "  from the driver:  $(grep -c 'uc_intg_denonmarantz' <<<"$lines")"
    echo "  from the library: $(grep -cE 'denon_marantz(_[a-z]+)*:' <<<"$lines")"
    echo "  'connected in' (info):         $(grep -c 'connected in' <<<"$lines")"
    echo "  'the start has ended' (debug): $(grep -c 'the start has ended' <<<"$lines")"
    echo "  'telnet connected' (debug):    $(grep -c 'telnet connected' <<<"$lines")"
    echo "Warnings and errors (newest first, at most 20):"
    awk -F'\t' '$3 !~ /^(DEBUG|INFO|NOTICE)$/' <<<"$lines" | head -n 20
}

save() {
    printf '%s\n' "$@" >>"$RESULTS"
}

# Asks the question $1 until the answer is y or n. Sets REPLY to yes or no.
ask_yes_no() {
    local answer=""
    while [[ ! "$answer" =~ ^[yYnN]$ ]]; do
        read -r -p "$1 y + Enter = yes, n + Enter = no: " answer
    done
    if [[ "$answer" =~ ^[yY]$ ]]; then
        REPLY=yes
    else
        REPLY=no
    fi
}

# Result lines of the command of the current step. `step` saves them after its result line.
STEP_LINES=()

# Gives the cues of the step "Changed feature without adding the entity again" one at a time and
# asks what the Remote shows. Sends nothing to the receiver.
feature_check() {
    local option="Receiver has an AM/FM tuner"
    STEP_LINES=()
    read -r -p "Open the media player of the receiver on the Remote. Then press Enter: " _
    ask_yes_no "Does the media player screen show channel up and down buttons?"
    STEP_LINES+=("- Channel buttons at the start: $REPLY")
    echo "Leave the media player screen open on the Remote. Press no button on it."
    echo "In the web configurator, start the setup: 'Configuration mode' > 'Configure a receiver' > Next."
    echo "Change only '$option' to its other value. Press Next."
    read -r -p "When the setup has ended with success, press Enter: " _
    ask_yes_no "Screen left open: does it show channel up and down buttons now?"
    STEP_LINES+=("- After the change of '$option', screen left open: $REPLY")
    read -r -p "Close the media player screen on the Remote and open it again. Then press Enter: " _
    ask_yes_no "Screen opened again: does it show channel up and down buttons now?"
    STEP_LINES+=("- After the change of '$option', screen opened again: $REPLY")
    echo "Set the option back: start the setup again and change only '$option' to its first value."
    read -r -p "When the setup has ended with success, close and open the media player screen. Then press Enter: " _
    ask_yes_no "Option set back, screen opened again: does it show channel up and down buttons now?"
    STEP_LINES+=("- After the option is set back, screen opened again: $REPLY")
}

# step TITLE PREPARE DO WATCH [COMMAND]
step() {
    STEP=$((STEP + 1))
    local title="$1" prepare="$2" todo="$3" watch="$4" cmd="${5:-}"
    if ! selected "$STEP"; then
        return
    fi
    while true; do
        echo
        echo "================================================================"
        echo "Step $STEP: $title"
        echo "================================================================"
        echo "Prepare:"
        echo "$prepare" | sed 's/^/  /'
        echo "Do:"
        echo "$todo" | sed 's/^/  /'
        echo "Watch for:"
        echo "$watch" | sed 's/^/  /'
        if [[ -n "$cmd" ]]; then
            echo "Command:"
            echo "  $cmd"
        fi
        echo
        if [[ -n "$cmd" ]]; then
            read -r -p "Enter = run the command, s + Enter = skip this step, q + Enter = quit: " key
        else
            read -r -p "Enter = start this step, s + Enter = skip this step, q + Enter = quit: " key
        fi
        case "$key" in
            q | Q)
                save "" "Stopped at step $STEP."
                echo "Results: $RESULTS"
                exit 0
                ;;
            s | S)
                save "" "## $STEP. $title" "" "- Result: SKIPPED"
                return
                ;;
            *)
                # Enter or any other key: run the step.
                ;;
        esac
        if [[ -n "$cmd" ]]; then
            echo "----- command output -----"
            eval "$cmd"
            echo "--------------------------"
        fi
        echo
        answer=""
        while [[ ! "$answer" =~ ^[yYnNrR]$ ]]; do
            read -r -p "Result: y + Enter = as expected, n + Enter = not as expected, r + Enter = run the step again: " answer
        done
        case "$answer" in
            r | R) continue ;;
            y | Y)
                read -r -p "Note (optional), then Enter: " note
                save "" "## $STEP. $title" "" "- Result: OK"
                ;;
            *)
                read -r -p "What happened? Type it, then Enter: " note
                save "" "## $STEP. $title" "" "- Result: NOT OK"
                ;;
        esac
        if ((${#STEP_LINES[@]})); then
            save "${STEP_LINES[@]}"
            STEP_LINES=()
        fi
        if [[ -n "${note:-}" ]]; then
            save "- Note: $note"
        fi
        note=""
        return
    done
}

echo "Manual test of the Denon and Marantz integration."
echo "Results are saved to: $RESULTS"
echo "Driver configuration: $CONFIG_DIR"
if [[ "$MODE" = remote ]]; then
    echo "Driver log: log export of the Remote (last step)"
else
    echo "Driver log: ${LOG:-RustRover console}"
fi
echo
echo "Rules for this test:"
echo "  - Steps that can make sound or change the volume say so. Press s + Enter to skip a step you do not want."
echo
# The answers are kept for the next run. Enter keeps the last answer.
SETUP_FILE="$PWD/.manual-test-setup"
avr="" remote=""
if [[ -f "$SETUP_FILE" ]]; then
    { read -r avr; read -r remote; } <"$SETUP_FILE"
fi
read -r -p "Receiver model, Enter = '${avr:-unknown}': " answer
avr="${answer:-${avr:-unknown}}"
read -r -p "Remote model and firmware version, Enter = '${remote:-unknown}': " answer
remote="${answer:-${remote:-unknown}}"
printf '%s\n' "$avr" "$remote" >"$SETUP_FILE"
# Empty when Cargo.lock has no git rev of the library.
library_rev=$(awk '/^name = "denon-marantz"$/ { f = 1 } /^$/ { f = 0 } f && /^source/ { if (sub(/.*rev=/, "")) { sub(/#.*/, ""); print } exit }' Cargo.lock 2>/dev/null)

# The Remote package is built from HEAD without local changes.
if [[ "$MODE" = remote ]]; then
    driver_version=$(git describe --match "v[0-9]*" --tags --always HEAD 2>/dev/null)
else
    driver_version=$(git describe --always --dirty 2>/dev/null)
fi

save "# Manual test $(date '+%Y-%m-%d %H:%M')" "" \
    "- Driver: ${driver_version:-unknown}" \
    "- Driver runs: $MODE" \
    "- Library: ${library_rev:-unknown}" \
    "- Receiver: $avr" \
    "- Remote: $remote"

# ---------------------------------------------------------------- driver and setup

# Step 1 starts the driver. When step 1 is not selected, start it here.
if [[ "$MODE" = script ]] && ! selected 1; then
    echo
    echo "Building and starting the driver..."
    $BUILD && start_driver
fi

if [[ "$MODE" = remote ]]; then
    step "Install the driver on the Remote" \
"HEAD is pushed and its Build & Release run has passed. The GitHub CLI (gh) is logged in.
The receiver is removed from the Python integration on the Remote. No driver of this integration runs
on the Mac, and its integration entry (from a run on the Mac) is deleted on the Remote. With more than
one Remote, do this on each Remote that runs this integration." \
"Press Enter. The script downloads the Remote package of HEAD and prints its path. Then in the web
configurator of each Remote: Integrations > Add new > Install custom, choose that file. An installed
older version is replaced (see 'Update' in README.md)." \
"The download prints the path of a file that ends with -aarch64.tar.gz.
The install ends without an error. The integration shows the version from the file name, for example
0.0.9-pre01g84959f4." \
"download_package"
elif [[ "$MODE" = ide ]]; then
    step "Start the driver" \
"The Mac and the Remote are on the same network as the receiver.
The receiver is removed from the Python integration on the Remote. The Python integration cannot
be stopped, but only one integration should be connected to the receiver." \
"Start the driver in RustRover with the run configuration from above." \
"The log shows 'Listening on: 0.0.0.0:9090' and 'configured receivers'." \
"recent_log 'Listening on|configured|mDNS|WARN|ERROR'"
else
    step "Build and start the driver" \
"The Mac and the Remote are on the same network as the receiver.
The receiver is removed from the Python integration on the Remote. The Python integration cannot
be stopped, but only one integration should be connected to the receiver." \
"Press Enter. The script builds the driver and starts it in the background." \
"The build ends without errors.
The output shows 'Driver started' and 'Listening on: 0.0.0.0:9090'." \
"$BUILD && start_driver"
fi

if [[ "$MODE" != remote ]]; then
    step "Find the driver on the Remote" \
"Open the web configurator of the Remote." \
"Integrations > Add new > look for 'Denon and Marantz AVR Network Receivers (Rust)'." \
"The driver is listed with the id denonavr_rs. If it is not listed, the mDNS publish failed: check the log." \
"recent_log 'mDNS|WARN|ERROR'"
else
    # Keep the step numbers the same in all modes.
    STEP=$((STEP + 1))
    if [[ -n "$SELECTION" ]] && selected "$STEP"; then
        echo "Step $STEP (Find the driver on the Remote) is not used when the driver is installed on the Remote."
    fi
fi

step "Setup: discovery and options" \
"The receiver is on or in network standby." \
"Start the setup. On the first page, leave 'Advanced setup' unticked. Press Next.
Pick the receiver. Press Next. Keep the defaults on the page 'Options for ...'. Press Next.
Then start the setup again: 'Configuration mode' > 'Configure a receiver' > Next. Press Next on the
next page without a change.
Then start the setup again with 'Advanced setup' ticked, and choose 'Configure a receiver': write the
'.local' host name of the receiver in the address field. Press Enter to list the names: use the line of the
receiver. Press Next. Open 'Configure a receiver' again, then cancel.
At the end, set the IP address of the receiver again in the same way." \
"A page 'Choose your Denon or Marantz AVR' has the receiver. The page 'Options for <name> (<model> -
<address>)' has these fields, with the defaults of the chosen receiver: show all sources, manufacturer,
connection mode, Dirac, AM/FM tuner, signal check time (5 s; not on receivers from before about 2016) and a
note.
'Device supports Dirac' shows the real value of the receiver.
On each page, all notes and field labels show in full: no text is cut or ends with '...'.
The setup ends with success in about a second.
The page 'Configure <name>' shows the same fields with the saved values. With 'Advanced setup' it also
shows the address.
With the '.local' name the setup also ends with success in a few seconds, the address field then shows
the name, and the entities stay available. This matters most with the driver installed on the Remote:
there the name is looked up by the Remote, not by the Mac." \
"local_names; read -r -p 'Do the steps above, then press Enter to show the log: ' _; $LOG_PROBLEMS"

step "Setup: entities" \
"Setup is done." \
"Add all entities of the receiver. Open the media player and the remote. Open the sensors. Then turn
the receiver off with the media player, look at the sensors again, and turn the receiver on again." \
"All entities are available. The media player shows the source, the sound mode and the volume.
With telnet the test receiver (Dirac, no tuner, no picture mode) has 13 selects and 30 sensors, besides the
media player and the remote. The number of switches and numbers depends on the sound settings that the
receiver has. A tuner adds 2 selects and 1 sensor. Without Dirac there is 1 select and 1 sensor less.
A sensor with a whole number shows it without '.0', for example '20', not '20.0'.
While the receiver is off, a sensor with a unit (for example dB) shows '--' without the unit, not
'-- dB'." \
"recent_log 'connected|WARN|ERROR'"

# ---------------------------------------------------------------- remote entity and setup

step "Pages and a held button" \
"$RECEIVER_ON
The driver runs without UC_PRESS_AND_HOLD: a held button is then a tap. The script and the Remote
start the driver without it. In RustRover the run configuration must not set it.
remote-sim tests the commands. Press no button in this step except cursor down: buttons on the pages
can make sound, change the volume or the source, or change settings." \
"Open each page of the remote entity (up to 15 pages). On the page with the cursor buttons, hold
cursor down for about 2 seconds." \
"Each page shows its buttons with their labels. The held button sends one command, not four." \
"$LOG_PROBLEMS"

# ---------------------------------------------------------------- wake

step "Sleep and wake of the Remote" \
"$RECEIVER_ON" \
"Open the media player entity and the sensors and note a few values. Let the Remote go to sleep for a
minute. Wake it and at once press a button that does not change the volume or the source, for example
cursor down. Then open the media player entity and the sensors again." \
"The command works at once, or in less than 3 seconds.
Right after the wake, the media player and the sensors show the same values as before the sleep: none
becomes empty or unknown. A value that was empty before the sleep (for example a video value without
a video signal) can stay empty. The digital codec can stay empty until the next source change.
The log shows 'connected in' and the time (with the driver on the Remote: see the log export step)." \
"recent_log 'connected in|network not ready|WARN|ERROR'"

# ---------------------------------------------------------------- press-and-hold

if [[ "$MODE" != remote ]]; then
    hold_log="read -r -p 'Do the steps above, then press Enter to show the log: ' _"
    hold_log+=" && recent_log 'Press-and-hold|hold ended|not repeated|WARN|ERROR'"
    if [[ "$MODE" = script ]]; then
        hold_prepare="Press Enter: the script starts the driver again with UC_PRESS_AND_HOLD=1. Then do
the steps below, and press Enter again to show the log."
        hold_command="PRESS_AND_HOLD=1 && start_driver && $hold_log"
    else
        hold_prepare="In RustRover, add UC_PRESS_AND_HOLD=1 to the environment variables of the run
configuration and restart the driver. Remove it again after this step. Press Enter, do the steps
below, and press Enter again to show the log."
        hold_command="$hold_log"
    fi
    step "Press-and-hold (optional)" \
"$RECEIVER_ON The volume is at or below -40 dB, for example -50 dB. Optional: s + Enter skips it.
$hold_prepare
The cursor part needs a TV that shows the menu of the receiver. Without it, do only the volume part." \
"Wait until the entities are available again. Open the remote entity.
Volume: hold the physical volume down button for about 2 seconds, then release it.
Cursor: open the menu of the receiver with a button of the remote entity, hold cursor down for about
2 seconds, then release it. Close the menu.
Media player: open the media player entity and hold the physical volume down button once more for about
2 seconds, then release it." \
"The volume only goes down, never up. While the button is held it goes down step by step: about 10
steps per second with the 0.5 dB step, about 5 per second with the 1 dB step. After the release it
moves at most one more step and then stays.
The menu selection moves down several lines while cursor down is held, about 5 per second, and stops at
the release, at most one line later.
At the press of a physical button the Remote firmware sends one tap before the hold (remote-ui#127):
one step at the press, a short pause (about 0.6 s), then the repeats. This extra step is expected.
With the media player open, the volume goes down in the same way as with the remote entity open.
The log shows 'Press-and-hold is on' and one line 'hold ended, repeats sent'
for each hold." \
"$hold_command"
else
    # Keep the step numbers the same in all modes. The driver on the Remote cannot get the variable.
    STEP=$((STEP + 1))
    if [[ -n "$SELECTION" ]] && selected "$STEP"; then
        echo "Step $STEP (Press-and-hold) is not used when the driver is installed on the Remote."
    fi
fi

# ---------------------------------------------------------------- changed feature

step "Changed feature without adding the entity again" \
"$RECEIVER_ON The media player of the receiver is added on the Remote.
The step changes the setup option 'Receiver has an AM/FM tuner' (the label can have more text in
brackets) and sets it back. With the option on, the media player has the channel up and down feature.
The script sends nothing to the receiver. Press no channel button: on a receiver with a tuner it changes
the station. The driver offers the tuner entities only while the option is on." \
"Press Enter. The script then gives one cue at a time and asks what the media player screen shows:
at the start, after the change of the option with the screen left open, after the screen is closed
and opened again, and after the option is set back. Do not remove or add the entity." \
"The step finds out if the Remote takes a changed feature of an entity that is not added again.
Each answer is a result, so there is no wrong answer. At the end, answer y if you did all parts, else n.
Expected: the buttons follow the option after the screen is closed and opened again, so the Remote takes
the new feature list. If they show only after the entity is added again, the Remote keeps the list from
the time when the entity was added: write that in the note. If the buttons never
show, also with the option on, the step proves nothing: the Remote may not show channel buttons on this
screen. Write that in the note." \
"feature_check"

if [[ "$MODE" = remote ]]; then
    step "Log export from the Remote" \
"The steps above are done. Allow about 5 minutes." \
"Start the setup with 'Advanced setup' ticked. On 'Configuration mode' choose 'Change the log level'
and then 'Debug for this driver only'. Press a few buttons that do not change the volume or the source.
Let the Remote sleep for a minute and wake it, so that the driver connects again. Within a minute after
the wake, export the log in the web configurator and save the file: the export can have only the newest
lines. Press Enter and type the path. At the end, choose the default on 'Change the log level' again." \
"The driver line count, 'connected in' and the debug counts are above 0. Each line under 'Warnings and
errors' is about a step above where something did not work." \
"check_export"
else
    step "Check the log for errors again" \
"The steps above are done." \
"Press Enter to show warnings and errors from the driver log." \
"Each WARN or ERROR line is about a step above where something did not work." \
"recent_log 'WARN|ERROR' 40"
fi

save "" "Done."
echo
echo "All steps done. Results: $RESULTS"
exit
}
