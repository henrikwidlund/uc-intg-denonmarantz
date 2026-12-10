#!/usr/bin/env bash
# Copyright (c) 2026 Henrik Widlund
# SPDX-License-Identifier: MPL-2.0
#
# Guided manual test with a real Remote and receiver.
#
# This script covers only what needs a real Remote: the driver is found with mDNS, the setup
# pages, the entities on the Remote, the pages and buttons of the remote entity (also a held
# button), adding and removing a second receiver, AirPlay track restart and track change, the
# sleep and wake of the Remote, and, with the driver installed on the Remote, a log export from
# the Remote with the debug log on. The program tools/remote-sim tests everything else, also the
# checks that ask the owner a question. Run it first.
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
# Usage: tools/manual_test.sh [steps]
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
BIN="$PWD/target/release/uc-intg-denonmarantz"
DRIVER_PID=""
SELECTION="$*"
STEP=0
# Debug lines of the driver and the library.
DRIVER_LOG_LEVEL="info,uc_intg_denonmarantz=debug,denon_marantz=debug"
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
    for f in "$CONFIG_DIR" "$LOG" "$CONFIG_DIR"/config.json* "$CONFIG_DIR/settings.json"; do
        if [[ -e "$f" ]] && [[ ! -w "$f" ]]; then
            echo "Cannot write $f. Check its owner (it may be root), fix it and run the script again."
            exit 1
        fi
    done
    touch "$LOG" || exit 1
fi
# check_export uses only lines of the Remote export from this time on (UTC, as in the export).
TEST_START_UTC=$(date -u '+%Y-%m-%d %H:%M:%S')
# recent_log shows only lines written after this point.
LOG_START=0
if [[ -n "$LOG" ]] && [[ -f "$LOG" ]]; then
    LOG_START=$(wc -c <"$LOG" | tr -d ' ')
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
    # A RUST_LOG of the caller is added after the default filter.
    UC_CONFIG_HOME="$CONFIG_DIR" RUST_LOG="$DRIVER_LOG_LEVEL${RUST_LOG:+,$RUST_LOG}" "$BIN" \
        </dev/null >>"$LOG" 2>&1 &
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
    # Log lines of the driver from this run, without the HTTP server lines.
    if [[ "$MODE" = remote ]]; then
        echo "The driver runs on the Remote. Its log is checked in the step 'Log export from the Remote'."
        return
    fi
    if [[ -z "$LOG" ]] || [[ ! -f "$LOG" ]]; then
        echo "No log file. Look in the RustRover console for lines with: ${1:-any text}"
        return
    fi
    tail -c "+$((LOG_START + 1))" "$LOG" | grep -v "actix_server" | grep -E "${1:-.}" | tail -n "${2:-15}"
}

trap stop_driver EXIT

# Downloads the Remote package of the Build & Release run of HEAD to test-results/remote-package.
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
    rm -rf test-results/remote-package
    if ! gh run download "$run" -p '*-aarch64' -D test-results/remote-package; then
        echo "Download failed. Artifacts are kept for 3 days: run 'gh run rerun $run', wait, try again."
        return
    fi
    find "$PWD/test-results/remote-package" -name '*.tar.gz'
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
    echo "  from the library: $(grep -cE 'denon_marantz(_[a-z]+)*(::|\])' <<<"$lines")"
    echo "  'connected in' (info):         $(grep -c 'connected in' <<<"$lines")"
    echo "  'the start has ended' (debug): $(grep -c 'the start has ended' <<<"$lines")"
    echo "  'telnet connected' (debug):    $(grep -c 'telnet connected' <<<"$lines")"
    echo "Warnings and errors (newest first, at most 20):"
    awk -F'\t' '$3 !~ /^(DEBUG|INFO|NOTICE)$/' <<<"$lines" | head -n 20
}

save() {
    printf '%s\n' "$@" >>"$RESULTS"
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

# The Remote package has the version of HEAD without local changes, as in build.yml.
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
    cargo build --release && start_driver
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
0.0.8-41-gfc028ae." \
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
"cargo build --release && start_driver"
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
"Start the setup. On the page 'Restore': leave 'Restore from backup' unticked.
On the page 'Setup mode': leave the address empty. Press Next.
Pick the receiver. Keep the defaults. Press Next. With more than one receiver, also press Next on the page
'Options for ...'.
Then start the setup again: 'Configuration mode' > 'Configure selected device' > Next. Press Next on the
next page without a change.
Then once more 'Configure selected device': write the host name of the receiver in the address field (for
example the name that the router shows). Press Next. Open 'Configure selected device' again, then cancel." \
"The page 'Setup mode' says that the address is optional and that the search finds receivers only on the
same network as this integration (the Remote, or the computer it runs on). A page 'Please choose your Denon
or Marantz AVR' has the receiver and these fields: show all sources, manufacturer, connection mode, Dirac,
AM/FM tuner, signal check time (5 s; not on receivers from before about 2016) and a note. With more than one
receiver to choose from, the fields come on the next page 'Options for <name> (<model> - <address>)', with the
defaults of the chosen receiver.
'Device supports Dirac' shows the real value of the receiver.
On each page, all notes and field labels show in full: no text is cut or ends with '...'.
The setup ends with success in about a second.
The page 'Configure your AVR' shows the address and the same fields with the saved values.
With the host name the setup also ends with success, and the address field then shows the host name." \
"recent_log 'discovering|adding|not found|host name|WARN|ERROR'"

step "Setup: entities" \
"Setup is done." \
"Add all entities of the receiver. Open the media player and the remote." \
"All entities are available. The media player shows the source, the sound mode and the volume.
With telnet the AVC-A10H (Dirac, no tuner, no picture mode) has 13 selects, 30 sensors, 6 switches and 2
numbers, besides the media player and the remote. A tuner adds 2 selects and 1 sensor. Without Dirac there
is 1 select and 1 sensor less." \
"recent_log 'connected|WARN|ERROR'"

# ---------------------------------------------------------------- remote entity and setup

step "Simple commands and pages" \
"$RECEIVER_ON
Select a source that plays nothing, or pause the playback: some page buttons (for example Pure
Direct, MultiEQ Off or ECO Off) can make the sound louder.
Buttons on these pages can make sound and change the volume. Press volume up only while the
receiver shows -45 dB or lower. Do not press the 'Up' buttons on the page 'Channel Levels'. Do not
press buttons on the pages 'Quick Select', 'Smart Select' and 'Zone Favorites': they can select a
source and a volume, or overwrite a saved favorite. Do not press buttons on the pages 'Inputs' and
'Tuner': they can change the source, and remote-sim checks the source changes. Do not press buttons
on the page 'Triggers': they can switch other devices. Buttons on the pages 'Main', 'Sound Modes',
'Channel Levels', 'Sound Tweaks', 'Standby', 'Dirac', 'Audyssey', 'ECO', 'Picture Mode' and 'Sleep
Timer' change settings: set them back by hand, and set the sleep timer back to Off. The repeated
command and the sequence must not use volume up or a source button." \
"Open the pages of the remote entity (up to 15 pages). Press a few buttons on each page that the text
above allows, also a repeated command and a sequence of two commands with a pause of 5 seconds (the
longest pause that the driver allows). Press volume down while the sequence runs. Hold a button that
does not change the volume or the source (for example cursor down) for about 2 seconds." \
"The buttons work. A held button sends one command, not four. A long sequence is answered at once and
the volume buttons still work while it runs." \
"$LOG_PROBLEMS"

step "Add and remove a second receiver" \
"At least one receiver is configured. A second receiver is on the network. Skip this step if you
do not have one." \
"Start the setup. On 'Configuration mode' choose the action 'Add a new device' and add the second
receiver. Add its entities. Then start the setup again, choose the second receiver in 'Configured
devices' and the action 'Delete selected device'." \
"The second receiver and its entities are added without a restart. After the delete, the first
receiver still works. Note what the Remote shows for the entities of the second receiver." \
"$LOG_PROBLEMS"

# ---------------------------------------------------------------- AirPlay

AIRPLAY_VOLUME="AirPlay makes sound. When AirPlay starts, it can set the receiver volume to the volume of
the phone or the Mac. So before you choose the receiver for AirPlay, set that volume to the lowest
step. After the start, check that the receiver shows -45 dB or lower. If it shows more, pause the
playback at once and press volume down on the Remote until it shows -45 dB or lower. Do not turn up
the volume on the phone or the Mac during the step: change the volume only with the Remote."

step "AirPlay: track restart" \
"$RECEIVER_ON
$AIRPLAY_VOLUME
Play a song with Apple Music over AirPlay to the receiver. Open the media player entity on the Remote." \
"Wait until the song has played for at least 20 seconds. In the Apple Music app, press 'previous'
once: the same song starts again." \
"Within about 2 seconds the progress bar on the Remote goes back to 0 and counts up again. It does not
stay at the old position or jump back to it." \
"$LOG_PROBLEMS"

step "AirPlay: track change" \
"$RECEIVER_ON
$AIRPLAY_VOLUME
Apple Music plays over AirPlay to the receiver. The media player entity on the Remote is open." \
"In the Apple Music app, press 'next' to go to the next song. Do it two more times, with about 10
seconds between them." \
"After each change, within about 2 seconds the Remote shows the title and artist of the new song, the
position starts at 0, and the length is the length of the new song. No value of the old song stays." \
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

if [[ "$MODE" = remote ]]; then
    step "Log export from the Remote" \
"The steps above are done. Allow about 5 minutes." \
"Start the setup. On the page 'Configuration mode' tick 'Debug log (for error reports, more log
lines)', choose the action 'Save settings' and press Next. Press a few buttons that do not change the
volume or the source. Let the Remote sleep for a minute and wake it, so that the driver connects
again. Within a minute after the wake, export the log in the web configurator and save the file: the
export can have only the newest lines. Press Enter and type the path. Then turn the debug log off
the same way: untick it, 'Save settings', Next." \
"The driver and library line counts are above 0. 'connected in' and 'the start has ended' are above 0.
'telnet connected' is above 0 with the connection mode 'Use Telnet connection'. These counts show that
the export has debug lines. Each line under 'Warnings and errors' is about a step above where
something did not work." \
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
