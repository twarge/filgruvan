#!/bin/zsh
# Regenerates Filgruvan's screenshots, light and dark: the web, the Mac, the
# iPad and the iPhone.
#
#   scripts/screenshots.sh [-o <folder>] [--no-build] [--install] [web] [macos] [ipad] [iphone]
#
# Each run starts a development server and fills it with the files of a made-up
# studio (scripts/screenshots/fill.py), and signs the apps in to that. On the
# Mac the app runs as a copy that Finder never hears of, see
# mac/Sources/App/ScreenshotMode.swift: the installed one stays as it is. In the
# Simulator the files are in the real Files app. With --install the images go
# into docs/screenshots/ as AVIF, where README.md (the web page) shows them.
# scripts/screenshots/kit.sh has the rest: the options, where files go, and
# what the Mac shots need.
#
# FILGRUVAN_DEV may name a built development server; otherwise cargo builds it.
# FILGRUVAN_IPAD and FILGRUVAN_IPHONE may name simulators to use, by their UDID,
# instead of ones of this script's own.
set -euo pipefail
cd "${0:A:h}/.."

APP=Filgruvan
PLATFORMS=(web macos ipad iphone)
source scripts/screenshots/kit.sh
kit_start "$@"

APPEARANCES=(light dark)
BUNDLE_ID=com.twarge.filgruvan
DERIVED=build/ScreenshotsDerivedData
IPAD="iPad Pro 13-inch (M5)"             # 2064x2752 in portrait, the App Store's 13-inch size
IPHONE="iPhone 17 Pro"                    # 1206x2622, the App Store's 6.3-inch size
PORT=8461
SERVER=http://localhost:$PORT

# shot name : window : what it is about : size : steps into the past. An empty
# name is the main shot.
MAC_SHOTS=(":history:house:1080x675:3" "Timeline:timeline:plan:620x480" "Share:share:photos:" "Status:status::480x520")
# shot name : what the Files app shows. "app" is Filer itself.
IPAD_SHOTS=(":house")
IPHONE_SHOTS=(":house" "App:app")

DEV=${FILGRUVAN_DEV:-server/target/debug/examples/dev}
if (( KIT_BUILD )) && [[ -z ${FILGRUVAN_DEV:-} ]]; then
    kit_step "Building the development server"
    (cd server && cargo build --quiet --example dev)
fi
kit_step "Filling a server"
scripts/screenshots/fill.py "$KIT_WORK/demo" $PORT "$DEV" "$KIT_WORK/demo.json"
"$DEV" "$KIT_WORK/demo" $PORT >"$KIT_WORK/server.log" 2>&1 &
served=$!
# kit.sh lets go of the Mac on exit, with a trap that takes the place of this.
finish() { kill $served 2>/dev/null || true; [[ -n ${KIT_HAS_LOCK:-} ]] && rm -rf "$KIT_LOCK"; return 0 }
trap finish EXIT INT TERM
until curl -fs $SERVER/healthz >/dev/null; do sleep 0.1; done

demo() { python3 -c 'import json, sys; d = json.load(open(sys.argv[1])); v = d["items"].get(sys.argv[2], d.get(sys.argv[2], "")); print(v if isinstance(v, str) else json.dumps(v))' "$KIT_WORK/demo.json" "$1"; }
# In base64, as a launch argument that looks like a list or a dictionary is read as one.
ACCOUNT=$(demo ann | base64)

if kit_wants web; then
    tool=$KIT_WORK/bin/web-shot
    [[ -x $tool && ! $KIT/web-shot.swift -nt $tool ]] || swiftc -O -o "$tool" "$KIT/web-shot.swift"
    web() {  # name look person path [more...]
        local out="$KIT_OUT/capture/$(kit_name Web "$1" $2)"
        "$tool" $SERVER "$3" "$4" 1240x775 $2 "$out" "${@:5}"
        # Rounded like a window, as the page it goes on may be of the same colour.
        magick "$out" \( +clone -alpha extract -fill black -colorize 100 -fill white -draw "roundrectangle 0,0,%[fx:w-1],%[fx:h-1],20,20" \) \
            -alpha off -compose CopyOpacity -composite "$KIT_OUT/web/${out:t}"
    }
    house=/files/$(demo house)
    for look in $APPEARANCES; do
        kit_step "Web $look"
        web "" $look "ann berg" $house & a=$!
        web Search $look "ann berg" "/search?q=cedar" 'document.querySelector("input[type=checkbox]").click(); await pause(1500)' & b=$!
        for job in $a $b; do wait $job || kit_fail "a web page couldn't be photographed"; done
    done
fi

if kit_wants macos; then
    if (( KIT_BUILD )); then
        kit_step "Building for macOS"
        xcodebuild -project mac/Filgruvan.xcodeproj -scheme Filgruvan -configuration Debug -destination platform=macOS \
            -derivedDataPath $DERIVED-Filgruvan CODE_SIGNING_ALLOWED=NO -quiet build
    fi
    built=$DERIVED-Filgruvan/Build/Products/Debug/Filgruvan.app
    # Neither of the two is to answer for the installed app: not to its links,
    # and not to Finder.
    register=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
    $register -u "$PWD/$built" 2>/dev/null || true
    rm -rf "$KIT_WORK/plain" && mkdir "$KIT_WORK/plain"
    ditto "$built" "$KIT_WORK/plain/Filgruvan.app"
    for key in CFBundleURLTypes UTExportedTypeDeclarations; do
        plutil -remove $key "$KIT_WORK/plain/Filgruvan.app/Contents/Info.plist"
    done
    app=$(kit_mac_copy "$KIT_WORK/plain/Filgruvan.app" $BUNDLE_ID.screenshots)
    rm -rf "$KIT_WORK/plain"
    kit_mac_lock
    trap finish EXIT INT TERM
    for look in $APPEARANCES; do
        for entry in $MAC_SHOTS; do
            IFS=: read -r name view item size earlier <<< "$entry"
            # That one is dark in any case.
            [[ $view == history && $look == dark ]] && continue
            kit_step "macOS $look ${name:-main}"
            kit_mac_shot "$app" "$(kit_name macOS "$name" $look)" -- -ScreenshotAccount "$ACCOUNT" -ScreenshotName Tidewater \
                -ScreenshotView $view -ScreenshotItem "${item:+$(demo $item)}" -ScreenshotWindow "$size" -ScreenshotEarlier "${earlier:-0}" -ScreenshotAppearance $look
        done
    done
    $register -u "$app" 2>/dev/null || true
fi

if (( KIT_BUILD )) && { kit_wants ipad || kit_wants iphone; }; then
    kit_step "Building for the iOS Simulator"
    xcodebuild -project mac/Filgruvan.xcodeproj -scheme Mobile -configuration Debug \
        -destination 'generic/platform=iOS Simulator' -derivedDataPath $DERIVED-Phone -quiet build
fi

sim_shots() {  # platform device udid-or-nothing shot...
    local platform=$1 device=$2 udid=$3 look entry name item note waited
    shift 3
    kit_step "Preparing ${udid:-$APP Screenshots ($device)}"
    if [[ -n $udid ]]; then
        device=$(xcrun simctl list -j | jq -r --arg udid $udid '([.devices[][] | select(.udid == $udid)][0].deviceTypeIdentifier) as $type
            | .devicetypes[] | select(.identifier == $type) | .name')
    else
        udid=$(kit_sim "$device")
    fi
    # Over the one that is there: the drive stays turned on.
    xcrun simctl install $udid $DERIVED-Phone/Build/Products/Debug-iphonesimulator/Filgruvan.app
    note=$(kit_sim_data $udid $BUNDLE_ID)/Documents/shown
    local -a account=(-ScreenshotAccount "$ACCOUNT" -ScreenshotName Tidewater)
    for look in $APPEARANCES; do
        kit_sim_appearance $udid $look
        for entry in "$@"; do
            IFS=: read -r name item <<< "$entry"
            kit_step "$platform $look ${name:-main}"
            local out=$(kit_name $platform "$name" $look)
            if [[ $item == app ]]; then
                # Or the status bar offers the way back to Files.
                xcrun simctl terminate $udid com.apple.DocumentsApp 2>/dev/null || true
                xcrun simctl terminate $udid $BUNDLE_ID 2>/dev/null || true
                kit_sim_shot $udid $BUNDLE_ID $out "$device" -- $account
                continue
            fi
            rm -f "$note"
            waited=0
            until [[ -f $note ]]; do
                # Again now and then, as out of sight it does nothing.
                if (( waited % 60 == 0 )); then
                    xcrun simctl terminate $udid $BUNDLE_ID 2>/dev/null || true
                    xcrun simctl launch $udid $BUNDLE_ID $account -ScreenshotItem "$(demo $item)" >/dev/null
                fi
                sleep 0.5
                (( ++waited == 40 )) && kit_warn "If this lasts: open Files in that simulator, choose Filer under Browse and turn it on. iOS asks this once."
                (( waited < 600 )) || kit_fail "the Files app never showed it"
            done
            sleep 6  # Files remembers the folder a little later
            # Once more by itself, or the status bar says how it was opened.
            KIT_SETTLE_DELAY=4 kit_sim_shot $udid com.apple.DocumentsApp $out "$device"
        done
    done
    xcrun simctl terminate $udid $BUNDLE_ID 2>/dev/null || true
    kit_sim_appearance $udid light
}

if kit_wants ipad; then sim_shots iPad "$IPAD" "${FILGRUVAN_IPAD:-}" $IPAD_SHOTS; fi
if kit_wants iphone; then sim_shots iPhone "$IPHONE" "${FILGRUVAN_IPHONE:-}" $IPHONE_SHOTS; fi

kit_finish
