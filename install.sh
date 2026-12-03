#!/usr/bin/env bash
set -euo pipefail

APP_NAME="sn6140-ctl"
BIN_DEST="/usr/local/bin/${APP_NAME}"
DESKTOP_DEST="/usr/local/share/applications/${APP_NAME}.desktop"
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"

info()  { printf '\033[1;34m[INFO]\033[0m %s\n' "$*"; }
warn()  { printf '\033[1;33m[WARN]\033[0m %s\n' "$*"; }
error() { printf '\033[1;31m[ERROR]\033[0m %s\n' "$*" >&2; }

if [[ "${EUID}" -eq 0 ]]; then
    error "Do not run this script directly as root. Run it as your regular user; sudo will be invoked only when needed."
    exit 1
fi

usage() {
    cat <<EOF
Usage: ./install.sh [OPTIONS]

Options:
  --uninstall   Remove ${BIN_DEST} and ${DESKTOP_DEST}
  -h, --help    Show this help message
EOF
}

uninstall() {
    info "Uninstalling ${APP_NAME}..."
    if [[ -f "${BIN_DEST}" ]]; then
        sudo rm -f "${BIN_DEST}"
        info "Removed ${BIN_DEST}"
    else
        warn "${BIN_DEST} not found."
    fi

    if [[ -f "${DESKTOP_DEST}" ]]; then
        sudo rm -f "${DESKTOP_DEST}"
        info "Removed ${DESKTOP_DEST}"
    else
        warn "${DESKTOP_DEST} not found."
    fi

    if command -v update-desktop-database >/dev/null 2>&1; then
        sudo update-desktop-database /usr/local/share/applications >/dev/null 2>&1 || true
    fi

    info "Uninstallation complete."
    exit 0
}

for arg in "$@"; do
    case "${arg}" in
        --uninstall) uninstall ;;
        -h|--help)   usage; exit 0 ;;
        *)
            error "Unknown option: ${arg}"
            usage
            exit 1
            ;;
    esac
done

detect_pkg_manager() {
    if command -v pacman >/dev/null 2>&1; then
        echo "pacman"
    elif command -v apt-get >/dev/null 2>&1; then
        echo "apt"
    elif command -v dnf >/dev/null 2>&1; then
        echo "dnf"
    elif command -v zypper >/dev/null 2>&1; then
        echo "zypper"
    else
        echo "unknown"
    fi
}

install_dependencies() {
    local need_build="$1"
    local pm
    pm="$(detect_pkg_manager)"
    info "Detected package manager: ${pm}"

    case "${pm}" in
        pacman)
            local pkgs=(pipewire wireplumber libpulse wayland libxkbcommon mesa fontconfig)
            if [[ "${need_build}" == "1" ]]; then
                pkgs+=(base-devel pkgconf)
                if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
                    pkgs+=(rust)
                fi
            fi
            info "Installing required packages via pacman..."
            sudo pacman -S --needed --noconfirm "${pkgs[@]}"
            ;;
        apt)
            local pkgs=(pipewire wireplumber pulseaudio-utils libwayland-client0 libxkbcommon0 libegl1 libgl1 libfontconfig1)
            if [[ "${need_build}" == "1" ]]; then
                pkgs+=(build-essential pkg-config libwayland-dev libxkbcommon-dev libgl1-mesa-dev libegl1-mesa-dev libfontconfig1-dev)
                if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
                    pkgs+=(curl)
                fi
            fi
            info "Installing required packages via apt-get..."
            sudo apt-get update
            sudo apt-get install -y "${pkgs[@]}"
            if [[ "${need_build}" == "1" ]] && { ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; }; then
                info "Installing Rust toolchain via rustup..."
                curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
                # shellcheck disable=SC1091
                source "${HOME}/.cargo/env"
            fi
            ;;
        dnf)
            local pkgs=(pipewire wireplumber pulseaudio-utils wayland-devel libxkbcommon-devel mesa-libGL-devel mesa-libEGL-devel fontconfig-devel)
            if [[ "${need_build}" == "1" ]]; then
                pkgs+=(gcc pkgconf-pkg-config)
                if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
                    pkgs+=(rust cargo)
                fi
            fi
            info "Installing required packages via dnf..."
            sudo dnf install -y "${pkgs[@]}"
            ;;
        zypper)
            local pkgs=(pipewire wireplumber pulseaudio-utils wayland-devel libxkbcommon-devel Mesa-libGL-devel Mesa-libEGL-devel fontconfig-devel)
            if [[ "${need_build}" == "1" ]]; then
                pkgs+=(gcc pkg-config)
                if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
                    pkgs+=(rust cargo)
                fi
            fi
            info "Installing required packages via zypper..."
            sudo zypper --non-interactive install "${pkgs[@]}"
            ;;
        *)
            warn "Unsupported package manager. Please ensure PipeWire, WirePlumber, pactl, Wayland/EGL/OpenGL/fontconfig libraries, and Rust (if building from source) are installed."
            ;;
    esac
}

find_prebuilt_binary() {
    if [[ -x "${SCRIPT_DIR}/${APP_NAME}" ]]; then
        echo "${SCRIPT_DIR}/${APP_NAME}"
    elif [[ -x "${SCRIPT_DIR}/target/release/${APP_NAME}" ]]; then
        echo "${SCRIPT_DIR}/target/release/${APP_NAME}"
    else
        echo ""
    fi
}

main() {
    local binary_path
    binary_path="$(find_prebuilt_binary)"

    if [[ -n "${binary_path}" ]]; then
        info "Found prebuilt binary: ${binary_path}"
        install_dependencies 0
    else
        info "No prebuilt binary found; building from source..."
        install_dependencies 1

        if [[ -f "${HOME}/.cargo/env" ]]; then
            # shellcheck disable=SC1091
            source "${HOME}/.cargo/env"
        fi

        if ! command -v cargo >/dev/null 2>&1; then
            error "cargo was not found in PATH after installing dependencies."
            exit 1
        fi

        info "Compiling ${APP_NAME} (release)..."
        (cd "${SCRIPT_DIR}" && cargo build --release)
        binary_path="${SCRIPT_DIR}/target/release/${APP_NAME}"
    fi

    if [[ ! -x "${binary_path}" ]]; then
        error "Expected binary not found at ${binary_path}"
        exit 1
    fi

    info "Installing binary to ${BIN_DEST}..."
    sudo install -Dm755 "${binary_path}" "${BIN_DEST}"

    info "Creating desktop entry at ${DESKTOP_DEST}..."
    sudo mkdir -p "$(dirname "${DESKTOP_DEST}")"
    sudo tee "${DESKTOP_DEST}" >/dev/null <<EOF
[Desktop Entry]
Type=Application
Name=SN6140 Audio Controller
Comment=Sample rate and bit depth controller for the Senary/Conexant SN6140 HDA codec
Exec=${BIN_DEST}
Icon=audio-card
Terminal=false
Categories=AudioVideo;Audio;Settings;
StartupWMClass=${APP_NAME}
EOF
    sudo chmod 644 "${DESKTOP_DEST}"

    if command -v update-desktop-database >/dev/null 2>&1; then
        sudo update-desktop-database /usr/local/share/applications >/dev/null 2>&1 || true
    fi

    info "Installation complete! Launch '${APP_NAME}' from your application menu or terminal."
}

main
