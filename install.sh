#!/bin/bash
set -euo pipefail

box=pengvin
box_image=docker.io/library/archlinux:latest
box_mark=/etc/pengvin-installer-box
box_packages=(base-devel git python python-numpy rustup glslang ninja cmake unzip 7zip vulkan-headers vulkan-icd-loader
  libxcb libx11 libxshmfence libxrandr wayland libpipewire pipewire libxcursor libxi libxkbcommon-x11 fontconfig
  alsa-lib libpulse mesa)
export GIT_TERMINAL_PROMPT=0 GIT_NO_REPLACE_OBJECTS=1
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE

stop() {
  printf '%s\n' "$1" >&2
  exit "${2:-12}"
}

step() {
  printf '\n==> %s\n' "$1"
}

progress() {
  [[ $mode != --update || -z $report ]] || printf '::pengvin::%s\n' "$*"
}

contained() {
  [[ -e /run/.containerenv || -e /.dockerenv ]]
}

box_needed() {
  ! contained || return 1
  [[ $(. /etc/os-release && echo "${ID:-}") == steamos ]] && return 0
  [[ -e /run/ostree-booted ]] || return 1
  local tool
  for tool in cc glslangValidator rustup cargo; do
    command -v "$tool" >/dev/null || return 0
  done
  return 1
}

enter_box() {
  command -v distrobox >/dev/null ||
    stop "Install Distrobox first: on this system PengVIn builds in a box of its own."
  local script reply reported code=0 helper= arg src_dir= has_dist_bin=false has_checkout=false
  local -a box_args=()
  if [[ -f ${BASH_SOURCE[0]:-} ]]; then
    script=$(<"${BASH_SOURCE[0]}")
    src_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
  elif [[ -n ${BASH_EXECUTION_STRING:-} ]]; then
    script=$BASH_EXECUTION_STRING
  else
    stop "Run install.sh from its file."
  fi
  if ! distrobox list --no-color | awk -F'|' -v box="$box" '{ gsub(/ /, "", $2) } $2 == box { found = 1 } END { exit !found }'; then
    step "Setting up the $box Distrobox to build in"
    local nvidia=()
    # Without /usr/lib32, Distrobox 1 puts the 32-bit libraries where the 64-bit ones belong.
    ! compgen -G '/usr/lib*/libGLX_nvidia.so.0' >/dev/null || nvidia=(--nvidia --pre-init-hooks 'mkdir -p /usr/lib32')
    distrobox create --yes --name "$box" --image "$box_image" "${nvidia[@]}" --init-hooks "touch $box_mark" >&2 ||
      stop "Could not create the $box Distrobox."
  fi
  # Copy a host-only --dist-bin (e.g. an AppImage FUSE mount under /tmp) into $HOME so the box can execute it.
  for arg in "$@"; do
    if [[ $arg == --dist-bin=* ]]; then
      has_dist_bin=true
      local src_bin=${arg#*=}
      if [[ -x $src_bin && $src_bin != "$HOME"/* ]]; then
        mkdir -p "$data/staging"
        helper=$(mktemp "$data/staging/dist-helper.XXXXXXXX")
        cp -f -- "$src_bin" "$helper" && chmod 755 "$helper" || stop "Could not stage distribution helper for Distrobox."
        box_args+=("--dist-bin=$helper")
        continue
      fi
    elif [[ $arg == --checkout=* ]]; then
      has_checkout=true
    fi
    box_args+=("$arg")
  done
  # Preserve the checkout path across `bash -c "$script"` so `./PengVIn/install.sh` run outside the checkout still finds it.
  if [[ -n $src_dir && -f $src_dir/crates/pengvin-dist/Cargo.toml ]]; then
    if [[ $has_checkout == false ]]; then
      box_args+=("--checkout=$src_dir")
    fi
    if [[ $has_dist_bin == false && $src_dir != "$HOME"/* ]]; then
      local prebuilt
      for prebuilt in "$src_dir/target/release/pengvin-dist" "$src_dir/target/quick/pengvin-dist"; do
        if [[ -x $prebuilt ]]; then
          mkdir -p "$data/staging"
          helper=$(mktemp "$data/staging/dist-helper.XXXXXXXX")
          cp -f -- "$prebuilt" "$helper" && chmod 755 "$helper" || stop "Could not stage distribution helper for Distrobox."
          box_args+=("--dist-bin=$helper")
          break
        fi
      done
    fi
  fi
  reply=$(mktemp "$HOME/.pengvin-install.XXXXXXXX")
  trap 'rm -f -- "$reply" "${helper:-}"' EXIT
  distrobox enter -n "$box" -- /bin/bash -c '
    reply=$1; shift
    report_exit() { echo "$?" >"$reply"; }
    trap report_exit EXIT
  '"$script" install.sh "$reply" "${box_args[@]}" || code=$?
  if [[ $code == 1 ]] && read -r reported <"$reply"; then
    case $reported in 12|14|20|30|40) code=$reported ;; esac
  fi
  exit "$code"
}

own_box() {
  [[ ${CONTAINER_ID:-} == "$box" ]] && contained || return 1
  [[ -e $box_mark ]] && command -v pacman >/dev/null && return 0
  printf 'The %s Distrobox was not made by this installer, so it installs nothing in it.\n' "$box" >&2
  return 1
}

box_tools() {
  local listed lacking
  listed=$(pacman -T "${box_packages[@]}") && return 0
  mapfile -t lacking <<<"$listed"
  step "Installing the build tools in the $box Distrobox"
  sudo -n pacman -Syu --needed --noconfirm "${lacking[@]}" >&2 || stop "Could not install the build tools."
}

resolve_dist_bin() {
  if [[ -n $dist_bin ]]; then
    [[ -x $dist_bin ]] || stop "Distribution helper not executable: $dist_bin"
    return 0
  fi
  if [[ -x $pengvin ]] && "$pengvin" dist --help >/dev/null 2>&1; then
    dist_bin=$pengvin
    return 0
  fi
  if command -v pengvin-dist >/dev/null 2>&1; then
    dist_bin=$(command -v pengvin-dist)
    return 0
  fi
  if command -v pengvin >/dev/null 2>&1 && pengvin dist --help >/dev/null 2>&1; then
    dist_bin=$(command -v pengvin)
    return 0
  fi
  local script_dir=$checkout_dir
  if [[ -z $script_dir && -f ${BASH_SOURCE[0]:-} ]]; then
    script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
  fi
  if [[ -n $script_dir && -f $script_dir/crates/pengvin-dist/Cargo.toml ]]; then
    local candidate
    for candidate in \
      "$script_dir/target/release/pengvin-dist" \
      "$script_dir/target/quick/pengvin-dist" \
      "$data/staging/dist-target/release/pengvin-dist"; do
      if [[ -x $candidate ]]; then
        dist_bin=$candidate
        return 0
      fi
    done
    if command -v cargo >/dev/null 2>&1; then
      step "Preparing the installer"
      mkdir -p "$data/staging"
      (cd "$script_dir" && CARGO_TARGET_DIR="$data/staging/dist-target" cargo build --release --locked -p pengvin-dist) >&2 ||
        stop "Could not prepare the installer." 40
      dist_bin=$data/staging/dist-target/release/pengvin-dist
      return 0
    fi
  fi
  stop "Run the PengVIn installer or start ./install.sh from the PengVIn folder."
}

require_build_tools() {
  if ! command -v cc >/dev/null; then
    local id
    for id in $(. /etc/os-release && echo "${ID:-} ${ID_LIKE:-}"); do
      case $id in
        arch | cachyos | manjaro | endeavouros) stop "Install GCC first: sudo pacman -S --needed gcc" ;;
        fedora | nobara | rhel | centos) stop "Install GCC first: sudo dnf install gcc" ;;
        debian | ubuntu | linuxmint | pop) stop "Install GCC first: sudo apt install gcc" ;;
      esac
    done
    stop "Install a C compiler first."
  fi
  if [[ -f $build/crates/pengvin-gpu/build.rs ]] && ! command -v glslangValidator >/dev/null; then
    local id
    for id in $(. /etc/os-release && echo "${ID:-} ${ID_LIKE:-}"); do
      case $id in
        arch | cachyos | manjaro | endeavouros) stop "Install glslang: sudo pacman -S --needed glslang" ;;
        fedora | nobara | rhel | centos) stop "Install glslang: sudo dnf install glslang" ;;
        debian | ubuntu | linuxmint | pop) stop "Install glslang: sudo apt install glslang-tools" ;;
      esac
    done
    stop "Install glslangValidator to compile the shaders."
  fi
  if ! command -v rustup >/dev/null || ! command -v cargo >/dev/null; then
    stop "Install Rustup first: https://rustup.rs"
  fi
}

# A developer's own host instead of signed BitTorrent releases: main and unstable are kept in a bare mirror, unsigned.
sync_mirror() {
  progress sync
  [[ -d $store ]] || git init -q --bare "$store" || stop "Cannot create $store" 30
  local name quiet
  # A branch the host no longer carries must not keep the commit an earlier fetch left.
  for name in main unstable; do
    git -C "$store" update-ref -d "refs/heads/$name" || stop "Cannot clear the earlier $name release from $store." 30
  done
  if [[ $fetch != git && $fetch != gh ]]; then
    bash -c "$fetch" fetch "$store" "$host" >&2 || stop "Could not fetch PengVIn from $host." 20
    return
  fi
  [[ $fetch == git ]] || command -v gh >/dev/null || stop "Install the GitHub CLI (gh) first."
  # A host may carry only main: the unstable channel then has no release.
  for name in main unstable; do
    quiet=/dev/stderr
    [[ $name == main ]] || quiet=/dev/null
    if [[ $fetch == gh ]]; then
      git -C "$store" -c credential.helper= -c 'credential.helper=!gh auth git-credential' -c fetch.fsckObjects=true \
        fetch -q --no-tags "$host" "+refs/heads/$name:refs/heads/$name" >&2
    else
      git -C "$store" -c fetch.fsckObjects=true fetch -q --no-tags "$host" "+refs/heads/$name:refs/heads/$name" >&2
    fi 2>"$quiet" || [[ $name == unstable ]] || stop "Could not fetch PengVIn from $host." 20
  done
}

sync_release() {
  if [[ -n $host ]]; then sync_mirror; return; fi
  if [[ $radicle == true ]]; then
    progress sync
    radicle_revision "$branch" --refresh >/dev/null || exit 20
    return
  fi
  local -a dist_args=()
  [[ -z $report ]] || dist_args+=(--progress)
  [[ $installer != true ]] || dist_args+=(--installer)
  [[ $mode != --check ]] || dist_args+=(--quiet)
  "$dist_bin" dist sync "${dist_args[@]}" || exit 20
}

radicle_revision() {
  local channel=$1
  shift
  [[ $channel != unstable ]] || set -- "$@" --unstable
  "$dist_bin" dist radicle "$@"
}

revision() {
  if [[ $radicle == true ]]; then radicle_revision "$1"; return; fi
  if [[ -n $host ]]; then
    git -C "$store" rev-parse --verify -q "refs/heads/$1^{commit}" || return 20
    return 0
  fi
  local -a verify_args=()
  [[ $1 != unstable ]] || verify_args+=(--unstable)
  [[ $installer != true ]] || verify_args+=(--installer)
  "$dist_bin" dist verify "${verify_args[@]}" 2>/dev/null || return 20
}

check_revision() {
  local attempt
  previous=$(git -C "$src" rev-parse --verify -q "$refs/$branch" 2>/dev/null) || previous=
  if [[ -n $host ]]; then
    # A developer's host is taken as it is: no signature, and it may rewrite its history.
    release=$(revision "$branch") || stop "$host has no $branch branch." 20
    return 0
  fi
  for attempt in first retry; do
    if [[ $attempt == retry ]]; then
      [[ $sources == false && $synced == true ]] || break
      sync_release
    fi
    release=$(revision "$branch") || continue
    if [[ -z $previous ]] || git -C "$store" merge-base --is-ancestor "$previous" "$release" 2>/dev/null; then
      return 0
    fi
    git -C "$src" merge-base --is-ancestor "$release" "$previous" 2>/dev/null ||
      stop "This release does not follow your last verified update." 30
  done
  [[ -n $release ]] || stop "No recent release could be verified." 20
  stop "Only an older version is available." 20
}

repository() {
  [[ $(git -C "$1" rev-parse --is-inside-work-tree --show-prefix 2>/dev/null) == true ]]
}

prepare_source() {
  local kept
  if [[ -e $src || -L $src ]] && ! { repository "$src" && git -C "$src" fsck --full --no-dangling --no-progress >/dev/null 2>&1; }; then
    kept=$src.$(date +%Y%m%d-%H%M%S)
    mv -T "$src" "$kept" || stop "Cannot move $src out of the way." 30
    printf 'The damaged checkout was moved to %s.\n' "$kept" >&2
  fi
  if [[ ! -e $src ]]; then
    git init -q "$src" || stop "Cannot create $src" 30
  fi
}

fetch_commit() {
  git -C "$src" cat-file -e "$1^{commit}" 2>/dev/null && return 0
  git -C "$src" -c fetch.fsckObjects=true fetch -q --no-tags --no-write-fetch-head "$store" "$1" ||
    stop "Could not read the downloaded files." 20
}

fetch_source() {
  local target=${restore:-$release}
  progress verify "${target:0:12}"
  fetch_commit "$release"
  [[ -z $host ]] || return 0
  local head other channel=main
  head=$(installed_commit) || return 0
  # A build installed from another host need not be in the signed history: the release replaces it.
  [[ -z $(git -C "$src" for-each-ref --points-at "$head" refs/pengvin-host/) ]] || return 0
  if [[ $head == "$previous" ]] || git -C "$src" merge-base --is-ancestor "$head" "$release"; then
    return
  fi
  if [[ $branch == main ]]; then channel=unstable; fi
  if ! other=$(git -C "$src" rev-parse --verify -q "refs/pengvin/$channel"); then
    other=$(revision "$channel") || stop "No recent release could be verified for $channel." 20
    git -C "$store" merge-base --is-ancestor "$head" "$other" || stop "The installed build is not in the $channel history." 30
    git -C "$src" update-ref "refs/pengvin/$channel" "$head" || stop "Cannot save the $channel revision." 30
    other=$head
  fi
  if [[ $head != "$other" ]]; then
    local restored
    restored=$(git -C "$src" rev-parse --verify -q refs/pengvin/restored) || restored=
    [[ $head == "$restored" && -n $other ]] && git -C "$src" merge-base --is-ancestor "$head" "$other" ||
      stop "The release does not follow the installed build." 30
  fi
  git -C "$src" merge-base "$head" "$release" >/dev/null || stop "The channels have no shared history." 30
}

save_revision() {
  local action="delete $refs/restored"
  if [[ -n $restore ]]; then action="update $refs/restored $restore"; fi
  git -C "$src" update-ref --stdin <<EOF || stop "Cannot save the $branch revision." 30
update $refs/$branch $tip
$action
EOF
}

open_installed() {
  local reply pid ready
  exec {reply}< <(exec setsid "$pengvin" gui --report-opened 0>&1 1>/dev/null 2>&1 9>&-)
  pid=$!
  if IFS= read -r -n 1 -t 30 ready <&"$reply" && [[ $ready == $'\1' ]]; then
    exec {reply}<&-
    opened=true
    return 0
  fi
  exec {reply}<&-
  kill -KILL "$pid" 2>/dev/null || :
  wait "$pid" 2>/dev/null || :
  return 1
}

install_release() {
  local kept current=$data/current code=0 previous= legacy=false
  kept=$(readlink "$current") || kept=
  rm -rf -- "$build"
  git clone -q --local --no-checkout --branch "$branch" "$store" "$build" &&
    git -C "$build" checkout -q --detach "$release" ||
    stop "Could not prepare the downloaded files." 30
  require_build_tools
  [[ $clean == false ]] || clean_builds
  if [[ -f $build/scripts/install-release.sh ]]; then
    (cd "$build" && bash scripts/install-release.sh "$target" "$report") || code=$?
  else
    legacy=true
    if [[ -n $kept && -d $current ]]; then
      previous=$(readlink -f "$current")
      rm -rf -- "$data/staging/previous"
      cp -al -- "$previous" "$data/staging/previous" || stop "Cannot keep the installed version." 40
    fi
    (build_release) || code=$?
  fi
  progress confirm
  if ((code == 0)) && installed && "$pengvin" --version >/dev/null; then
    if $legacy; then
      if [[ -n $restore ]]; then
        git -C "$src" checkout -q --detach "$release" || code=30
      fi
      rm -rf -- "$data/staging/old-source"
      if ((code == 0)) && [[ -e $data/build ]]; then mv -T "$data/build" "$data/staging/old-source" || code=40; fi
      if ((code == 0)) && ! mv -T "$build" "$data/build"; then
        [[ ! -e $data/staging/old-source ]] || mv -T "$data/staging/old-source" "$data/build"
        code=40
      fi
    fi
    if ! $legacy && [[ $mode == install && -n ${WAYLAND_DISPLAY:-}${DISPLAY:-} ]]; then
      record_channel
      open_installed || code=40
    fi
    if ((code == 0)); then
      rm -rf -- "$data/staging/previous" "$data/staging/old-source"
      return 0
    fi
  fi
  if [[ -n $kept ]]; then
    if [[ -n $previous && ! -e $previous ]]; then mv -T "$data/staging/previous" "$previous"; fi
    ln -sfT "$kept" "$data/.current" && mv -T "$data/.current" "$current" || stop "Cannot restore the previous version." 40
  elif [[ -L $current ]]; then
    rm -f -- "$current"
  fi
  ((code == 0)) || exit "$code"
  stop "The new version did not start." 40
}

fetch_crates() {
  local command=(cargo fetch --locked --target x86_64-unknown-linux-gnu)
  (cd "$build" && "${command[@]}" --offline) >/dev/null 2>&1 && return
  step "Downloading what the build needs"
  (cd "$build" && "${command[@]}") >&2 && return
  step "Downloading again, one file at a time"
  (cd "$build" && CARGO_HTTP_MULTIPLEXING=false CARGO_NET_RETRY=10 CARGO_HTTP_TIMEOUT=60 "${command[@]}") >&2 ||
    stop "Could not download what the build needs. Check your connection and try again." 20
}

build_release() {
  progress build
  fetch_crates
  step "Building PengVIn"
  local jobs=() count
  if [[ $installer == true && -z ${CARGO_BUILD_JOBS:-} ]]; then
    count=$(awk '/^MemAvailable:/ {print int($2 / 2097152)}' /proc/meminfo)
    if ((count < 1)); then count=1; fi
    if ((count > 8)); then count=8; fi
    if ((count < $(nproc))); then jobs=(--jobs "$count"); fi
  fi
  local features=()
  if grep -q '^interpreted = ' "$build/apps/pengvin/Cargo.toml"; then features=(--no-default-features --features launcher); fi
  (cd "$build" && CARGO_TARGET_DIR=$target cargo build --release --locked -p pengvin "${features[@]}" "${jobs[@]}") || stop "Build failed." 40
  "$target/release/pengvin" --version >/dev/null || stop "The new build does not start." 40
  progress install
  # Cheat Menu and Villain Wear build here only when switched on; the launcher builds the others
  # when a player switches them on.
  if [[ $("$target/release/pengvin" install --help 2>/dev/null) == *--source* ]]; then
    "$target/release/pengvin" install --source "$build" || stop "Installation failed." 40
  else
    install_older
  fi
}

# Cargo keeps every earlier build of PengVIn's own crates in the target folder, and each update adds
# another. With --clean-builds cargo removes them first; the crates PengVIn uses from crates.io stay.
# A failed clean leaves at most part of them, which the build makes again, so the update goes on.
clean_builds() {
  local folder command
  for folder in "$target" "$data/target"; do
    [[ -d $folder && ! -L $folder && ! -L $build ]] || continue
    command=(cargo clean --release --workspace --locked --offline --manifest-path "$build/Cargo.toml" --target-dir "$folder")
    step "Removing earlier builds: ${command[*]}"
    (cd "$build" && "${command[@]}") >&2 || printf 'Earlier builds were not removed.\n' >&2
  done
}

# Builds before on-demand mod builds take no --source: build their mods here, as they expect.
install_older() {
  local id mods=()
  for id in villain-wear cheat-menu; do
    grep -q "\"mods/$id\"" "$build/Cargo.toml" && mods+=(-p "$id")
  done
  if ((${#mods[@]})); then
    step "Building built-in mods"
    (cd "$build" && CARGO_TARGET_DIR=$target cargo build --release --locked "${mods[@]}") || stop "Build failed." 40
  fi
  local kerosene=()
  if [[ -f $build/mods/kerosene/Cargo.toml ]] && build_kerosene; then
    kerosene=(--kerosene "$build/mods/kerosene")
  fi
  "$target/release/pengvin" install ${kerosene[@]+"${kerosene[@]}"} || stop "Installation failed." 40
}

build_kerosene() {
  local cxx=${CXX:-c++}
  if ! command -v "${cxx%% *}" >/dev/null; then
    printf 'No C++ compiler found, so Kerosene is not installed.\n' >&2
    return 1
  fi
  step "Building Kerosene"
  (cd "$build" && CARGO_TARGET_DIR=$target cargo build --release --locked -p kerosene) && return
  printf 'Kerosene did not build, so it is not installed.\n' >&2
  return 1
}

installed_commit() {
  local current
  current=$(readlink -f "$data/current") || return 1
  current=${current##*/}
  current=${current%%-*}
  [[ $current =~ ^[a-f0-9]{12}$ ]] && git -C "$src" rev-parse --verify -q "$current^{commit}"
}

record_channel() {
  local folder channel=$branch
  folder=$(readlink -f "$data/current") || return 0
  [[ -z $host || $branch != main ]] || channel=host
  printf '%s %s\n' "$channel" "$release" >"$folder/.channel" && mv -f "$folder/.channel" "$folder/channel" || :
}

installed() {
  local current
  current=$(readlink -f "$data/current") || return 1
  [[ -x $pengvin && -s $pengvin && ${current##*/} == "${release:0:12}-"* ]]
}

main() {
  [[ $(uname -sm) == 'Linux x86_64' ]] || stop "PengVIn runs on x86-64 Linux, and this is $(uname -sm)"
  [[ $(id -u) != 0 ]] || stop "Run this as your own user, not as root."
  local data=${XDG_DATA_HOME:-}
  [[ $data == /* ]] || data=$HOME/.local/share
  data=$data/PengVIn
  local src=$data/src build=$data/staging/source target=$data/staging/target pengvin=$data/current/pengvin mode=install report= tool release
  local branch=main option tip restore= prepare=false history=false sources=false refresh=false synced=false opened=false store previous
  local clean=false radicle=false host= fetch=git refs=refs/pengvin installer=false dist_bin= checkout_dir=
  local args=("$@") boxed=false
  case ${1:-} in
    install | --check | --update) mode=$1; shift ;;
  esac
  for option; do
    case $option in
      --unstable) branch=unstable ;;
      --radicle) radicle=true ;;
      --progress) report=--progress ;;
      --installer) installer=true ;;
      --clean-builds) [[ $mode != --check ]] || stop "Cleaning builds requires an update."; clean=true ;;
      --prepare) [[ $mode == --check ]] || stop "Invalid update option."; prepare=true ;;
      --refresh) [[ $mode == --check ]] || stop "Refresh requires an update check."; refresh=true ;;
      --sources) [[ $mode == --check ]] || stop "Sources require an update check."; sources=true ;;
      --history) [[ $mode == --check ]] || stop "History requires an update check."; history=true ;;
      --dist-bin=*) dist_bin=${option#*=}; [[ -n $dist_bin ]] || stop "Invalid distribution helper path." ;;
      --checkout=*) checkout_dir=${option#*=}; [[ -n $checkout_dir ]] || stop "Invalid checkout path." ;;
      --host=*)
        host=${option#*=}
        [[ $host =~ ^[A-Za-z0-9/] && $host != *[[:space:]]* ]] || stop "Invalid update address."
        ;;
      --fetch=*) fetch=${option#*=}; [[ -n $fetch ]] || stop "Invalid fetch command." ;;
      --restore=*)
        restore=${option#*=}
        [[ $mode == --update && $restore =~ ^[a-f0-9]{40}$ ]] || stop "Invalid build ID." 30
        ;;
      *) stop "Unknown update option: $option" ;;
    esac
  done
  if [[ $radicle == true ]]; then
    [[ -z $host && $installer == false && $mode != install ]] || stop "Radicle is only available for launcher updates."
  fi
  if [[ $installer == true ]]; then
    [[ $mode == --update && -z $host && -z $restore && $branch == main ]] || stop "The installer only supports Stable."
  fi
  PATH=${CARGO_HOME:-$HOME/.cargo}/bin:$PATH
  if [[ $mode != --check ]] && box_needed; then
    enter_box "${args[@]}"
  fi
  if [[ $mode != --check ]] && own_box; then
    PATH=/usr/local/bin:/usr/bin:${CARGO_HOME:-$HOME/.cargo}/bin
    unset CC CXX CPATH CMAKE_PREFIX_PATH PKG_CONFIG_PATH LIBRARY_PATH LD_LIBRARY_PATH
    box_tools
    boxed=true
  fi
  for tool in git timeout flock awk; do
    command -v "$tool" >/dev/null || stop "Install $tool first."
  done
  if [[ -n $host ]]; then
    # Each host has its own mirror, so switching hosts never answers with another host's release.
    store=$data/mirrors/$(printf %s "$host" | git hash-object --stdin) refs=refs/pengvin-host
  else
    resolve_dist_bin
    if [[ $radicle == true ]]; then store=$data/mirrors/radicle; else store=$data/mirrors/dist; fi
  fi
  if [[ $mode != --check ]]; then
    mkdir -p "$data/staging"
    exec 9>>"$data/update.lock"
    flock -n 9 || stop "Another update is running." 14
    if [[ -d $src/target && ! -L $src/target && ! -e $target ]]; then
      mv -T "$src/target" "$target" 2>/dev/null || :
    fi
  fi
  [[ $mode != install ]] || step "Checking for updates"
  if [[ $refresh == true && $radicle == false && -z $host && $sources == false && $prepare == false ]]; then
    local -a check_args=()
    [[ $branch != unstable ]] || check_args+=(--unstable)
    [[ $history == false ]] || check_args+=(--history)
    "$dist_bin" dist check "${check_args[@]}" || exit 20
    return
  fi
  if [[ $refresh == true || $mode == --update && -z $restore ]] ||
    { [[ $mode == install ]] && { [[ ! -d $store ]] || ! revision "$branch" >/dev/null 2>&1; }; }; then
    sync_release
    synced=true
  fi
  [[ -d $store ]] || stop "Check for updates to download PengVIn." 20
  if [[ $sources == true ]]; then
    printf '%s\0' "$store"
    for branch in main unstable; do
      (check_revision && printf '%s\0' "$release") || :
    done
    return
  fi
  check_revision
  if [[ $mode == --check ]]; then
    echo "$release"
    if [[ $history == true ]]; then
      git -C "$store" log -z --first-parent --no-show-signature --format='%H%x09%cs%x09%s%x09%B' "$release" -- ||
        stop "Cannot read the $branch history." 30
    fi
    return
  fi
  prepare_source
  fetch_source
  tip=$release
  if [[ -n $restore ]]; then
    git -C "$src" rev-list --first-parent --skip=1 "$tip" -- | grep -Fx "$restore" >/dev/null ||
      stop "That build is not in the $branch history." 30
    release=$restore
  fi
  save_revision
  if ! installed || ! "$pengvin" --version >/dev/null; then
    install_release
  elif [[ $installer == true || $boxed == true && $mode == install ]]; then
    if [[ $boxed == true || ! -f ${data%/*}/applications/pengvin.desktop ]]; then
      progress install
      "$pengvin" install || stop "Installation failed." 40
    fi
  fi
  record_channel
  [[ $mode == install ]] || return 0
  exec 9>&-
  if [[ -n ${WAYLAND_DISPLAY:-}${DISPLAY:-} ]]; then
    $opened || setsid -f "$pengvin" gui </dev/null >/dev/null 2>&1
    step "PengVIn is open, and it is in your application menu from now on"
  else
    step "PengVIn is in your application menu"
  fi
}

main "$@"
