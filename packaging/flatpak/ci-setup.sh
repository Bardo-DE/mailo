#!/usr/bin/env bash
# A GitHub Ubuntu runner made ready to build or try the Flatpak: flatpak, the packages named,
# and Flathub as the user's remote. For a throwaway runner: it uses sudo and lifts Ubuntu's
# restriction on unprivileged user namespaces, which the sandbox is made of.
#
#   ./packaging/flatpak/ci-setup.sh [package...]
set -euo pipefail

sudo apt-get update
# With what each recommends: flatpak-builder strips and unpacks with tools it only recommends.
sudo apt-get install -y flatpak "$@"
if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
    sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0
fi
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
