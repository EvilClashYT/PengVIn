set -euo pipefail

mode=$1
channel=$(awk -F '"' '/^channel = / {print $2}' <<<"$3")
dist_bin=${4:-}
cargo_home=${CARGO_HOME:-$HOME/.cargo}
PATH=$cargo_home/bin:$PATH
data=${XDG_DATA_HOME:-}
[[ $data == /* ]] || data=$HOME/.local/share
data=$data/PengVIn

# The window shows a message translated: its English text keeps {placeholders}, and the value of its one placeholder
# follows after a tab.
report() {
  local IFS=$'\t' event=$1
  shift
  printf '::pengvin::%s\n' "$event${*:+ $*}"
}

fail() {
  report error "$@"
  exit 1
}

machine() {
  [[ $(uname -sm) == 'Linux x86_64' ]] || fail 'PengVIn requires 64-bit Linux on an Intel or AMD processor.'
  ((EUID != 0)) || fail 'Run the installer as your own user.'
  grep -qw avx2 /proc/cpuinfo || fail 'This processor does not support AVX2.'
  local gpu= card path=$data free
  for card in /sys/class/drm/card[0-9]*/device/vendor; do
    [[ -r $card ]] || continue
    case $(<"$card") in
      0x1002) gpu=AMD; break ;;
      0x10de) gpu=NVIDIA ;;
      0x8086) gpu=${gpu:-Intel} ;;
    esac
  done
  printf '::pengvin::machine %s\t%s\n' "${NAME:-Linux}" "$gpu"
  case $gpu in
    AMD) ;;
    NVIDIA) report warning 'NVIDIA cards only run on Nightly, as a preview that is not ready to play.' ;;
    *) report warning 'No AMD graphics card detected. The stable release requires AMD RDNA 2 or newer.' ;;
  esac
  while [[ ! -d $path && $path != / ]]; do path=$(dirname "$path"); done
  [[ -w $path ]] || fail 'Your applications folder is not writable.'
  free=$(df -Pk "$path" | awk 'END {print $4}')
  if [[ ! -x $data/current/pengvin ]] && ((free < 6 * 1024 * 1024)); then
    fail 'Free at least 6 GiB on the drive where PengVIn will be built.'
  fi
  printf 'Linux x86-64 with AVX2\n%s\n' "${PRETTY_NAME:-Linux}"
  if [[ -n $gpu ]]; then printf '%s graphics\n' "$gpu"; fi
}

packages() {
  local family tool package installed
  local -a common=(git curl openssl tar make gcc python3 cmake ninja-build unzip) required=() missing=() command=()
  if [[ -e /run/ostree-booted || ${ID:-} == steamos ]] && [[ ! -e /run/.containerenv && ! -e /.dockerenv ]]; then
    command -v distrobox >/dev/null || fail 'Install Distrobox to build PengVIn on this system.'
    box=true
    report packages 'Build in Distrobox'
    return
  fi
  for family in ${ID:-} ${ID_LIKE:-}; do
    case $family in
      arch|cachyos|manjaro|endeavouros)
        required=(git curl openssl tar xz gcc make binutils pkgconf python glslang ninja cmake unzip 7zip vulkan-headers vulkan-icd-loader
          libxcb libx11 libxshmfence libxrandr wayland libpipewire libxcursor libxi libxss libxkbcommon-x11 fontconfig alsa-lib libpulse)
        command=(/usr/bin/pacman -S --needed --noconfirm)
        break ;;
      fedora|nobara|rhel|centos)
        required=("${common[@]}" xz gcc-c++ pkgconf-pkg-config glslang vulkan-headers vulkan-loader-devel alsa-lib-devel libxkbcommon-x11
          libX11 libXcursor libXi libXrandr libXScrnSaver libxshmfence libxcb libwayland-client fontconfig pulseaudio-libs pipewire-libs)
        command=(/usr/bin/dnf install -y)
        break ;;
      debian|ubuntu|linuxmint|pop)
        required=("${common[@]}" xz-utils build-essential pkg-config glslang-tools libvulkan-dev libasound2-dev libxkbcommon-x11-0
          libx11-6 libxcursor1 libxi6 libxrandr2 libxss1 libxshmfence1 libxcb1 libwayland-client0 libfontconfig1 libpulse0 libpipewire-0.3-0)
        command=(/usr/bin/apt-get install -y --no-remove)
        break ;;
    esac
  done
  if [[ ${command[0]:-} == */apt-get ]]; then
    installed=$(dpkg-query -W -f='${db:Status-Status} ${Package}, ${Provides}\n' | sed -n 's/^installed //p' | tr ',' '\n' | awk '{print $1}')
  fi
  if ((${#required[@]})); then
    for package in "${required[@]}"; do
      case ${command[0]} in
        */pacman) pacman -Qq "$package" &>/dev/null && continue ;;
        */dnf) rpm -q --quiet "$package" && continue ;;
        */apt-get) grep -qxF -- "$package" <<<"$installed" && continue ;;
      esac
      missing+=("$package")
    done
  fi
  if ((${#missing[@]})); then
    if ((${#missing[@]} == 1)); then report packages '1 package to install'; else report packages '{count} packages to install' "${#missing[@]}"; fi
    printf 'System packages: %s\n' "${missing[*]}"
    # By hand the package manager lists what it adds and asks first, so the shown command leaves out -y and --noconfirm.
    local shown=() part
    for part in "${command[@]}"; do
      [[ $part == -y || $part == --noconfirm ]] || shown+=("$part")
    done
    shown[0]=${shown[0]##*/}
    printf 'To install them yourself: sudo %s %s\n' "${shown[*]}" "${missing[*]}"
    report command "sudo ${shown[*]} ${missing[*]}"
    [[ $mode != check ]] || return 0
    command -v pkexec >/dev/null || fail 'Install the packages listed in the log and try again.'
    pkexec "${command[@]}" "${missing[@]}" || fail 'System packages were not installed. Check the log and try again.'
    report packages 'Installed'
    report command
  else
    report packages 'Already installed'
  fi
  for tool in cc c++ make git curl tar xz sha256sum flock timeout setsid glslangValidator; do
    command -v "$tool" >/dev/null || fail 'Install {tool} and try again.' "$tool"
  done
}

get() {
  curl -q --proto '=https' --proto-redir '=https' --fail --show-error --silent --location --retry 2 --connect-timeout 15 --max-time 600 -o "$1" "$2" || fail 'Could not download {file}. Check your connection and try again.' "$1"
  printf '%s  %s\n' "$3" "$1" | sha256sum --check --status || fail 'The downloaded {file} failed verification.' "$1"
}

rust() {
  report rust
  local added=false
  if ! command -v rustup >/dev/null; then
    added=true
    get rustup-init https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-unknown-linux-gnu/rustup-init dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
    chmod 700 rustup-init
    ./rustup-init -y --no-modify-path --profile minimal --default-toolchain none || fail 'Rustup could not be installed.'
  fi
  if rustup run "$channel" cargo --version >/dev/null 2>&1 && rustup run "$channel" rustfmt --version >/dev/null 2>&1 && rustup run "$channel" cargo-clippy --version >/dev/null 2>&1; then
    if $added; then report rust-ready 'Rust {version}' "$channel"; else report rust-ready 'Already installed'; fi
  else
    rustup toolchain install "$channel" --profile minimal --component rustfmt,clippy --no-self-update || fail 'Rust {version} could not be installed.' "$channel"
    report rust-ready 'Rust {version}' "$channel"
  fi
}

if [[ -r /etc/os-release ]]; then . /etc/os-release; fi
box=false
machine
if [[ $mode == check ]]; then
  packages
  exit
fi
mkdir -p "$data/staging"
exec 8>>"$data/installer.lock"
flock -n 8 || fail 'Another installation is running.'
work=$(mktemp -d "$data/staging/setup.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
cd "$work"
packages
rust
report sync
bash -c "$2" install.sh --update --progress --installer ${dist_bin:+--dist-bin="$dist_bin"}
printf 'PengVIn is ready.\n'
