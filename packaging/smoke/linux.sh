#!/usr/bin/env bash
# Install mailo's .deb or .rpm with the system's own tool, start it, and uninstall it. As root,
# on a system that is thrown away afterwards (a bare ubuntu or fedora container).
#
#   ./packaging/smoke/linux.sh deb|rpm <package> <mailo version> <package version>
#
# The package is installed first, alone, so what it declares is what `mailo --version` and the
# linker get. The window then needs what a desktop has and the package does not ask for (X11,
# xkbcommon, a Vulkan driver, a font), installed after, with a virtual display.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
format="${1:?deb or rpm}"
package="${2:?the package file}"
version="${3:?the mailo version}"
package_version="${4:?the package version}"
package="$(cd "$(dirname "$package")" && pwd)/$(basename "$package")"

fail() {
    echo "linux.sh: $1" >&2
    exit 1
}

case "$format" in
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        apt-get install -y --no-install-recommends "$package"
        installed=$(dpkg-query -W -f '${Version}' mailo)
        listed=$(dpkg -L mailo)
        ;;
    rpm)
        dnf install -y --setopt=install_weak_deps=False "$package"
        installed=$(rpm -q --qf '%{VERSION}' mailo)
        listed=$(rpm -ql mailo)
        ;;
    *) fail "deb or rpm, not $format" ;;
esac

[ "$installed" = "$package_version" ] || fail "installed version $installed, not $package_version"
said=$(mailo --version)
[ "$said" = "mailo $version" ] || fail "mailo --version says '$said', not 'mailo $version'"
if ldd /usr/bin/mailo | grep 'not found'; then
    fail "libraries are missing"
fi

files=(/usr/bin/mailo /usr/share/applications/io.github.PoHsuanLai.mailo.desktop
    /usr/share/metainfo/io.github.PoHsuanLai.mailo.metainfo.xml)
licences=(LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.txt)
# Where each format keeps them. A container image leaves the .deb's out as it does the README.
case "$format" in
    deb) licence_dir=/usr/share/doc/mailo ;;
    rpm)
        licence_dir=/usr/share/licenses/mailo
        for licence in "${licences[@]}"; do files+=("$licence_dir/$licence"); done
        ;;
esac
for size in 16 32 48 64 128 256 512; do
    files+=("/usr/share/icons/hicolor/${size}x${size}/apps/mailo.png")
done
for file in "${files[@]}"; do
    [ -s "$file" ] || fail "$file is not there"
done
# Container images leave documentation out on installing, so the README is only looked for in the
# package's list.
grep -qx /usr/share/doc/mailo/README.md <<<"$listed" || fail "the package has no README"
for licence in "${licences[@]}"; do
    grep -qx "$licence_dir/$licence" <<<"$listed" || fail "the package has no $licence"
done

case "$format" in
    deb)
        apt-get install -y --no-install-recommends \
            xvfb xdotool dbus fonts-dejavu-core libx11-6 libx11-xcb1 libxcursor1 libxrandr2 \
            libxi6 libxkbcommon0 libxkbcommon-x11-0 libvulkan1 mesa-vulkan-drivers libegl1 libgl1
        ;;
    rpm)
        dnf install -y --setopt=install_weak_deps=False \
            xorg-x11-server-Xvfb xdotool dbus-daemon dejavu-sans-fonts libX11 libX11-xcb \
            libXcursor libXrandr libXi libxkbcommon libxkbcommon-x11 vulkan-loader \
            mesa-vulkan-drivers mesa-libEGL mesa-libGL
        ;;
esac
home=$(mktemp -d)
mkdir -m 700 "$home/runtime"
HOME="$home" XDG_RUNTIME_DIR="$home/runtime" dbus-run-session -- "$here/window.sh" mailo

case "$format" in
    deb) apt-get purge -y mailo ;;
    rpm) dnf remove -y mailo ;;
esac
for file in "${files[@]}" /usr/share/doc/mailo/README.md; do
    [ ! -e "$file" ] || fail "$file is left after uninstalling"
done
echo "linux.sh: $format installed, started and uninstalled"
