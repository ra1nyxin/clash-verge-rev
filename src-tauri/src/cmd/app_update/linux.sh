#!/bin/bash
# Invoked once by pkexec. All caller-controlled values are positional arguments.
set -eu
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 077
kind=$1
case "$kind" in deb|rpm) ;; *) exit 1 ;; esac
dir=$(mktemp -d /var/tmp/cv-update.XXXXXXXX)
new="$dir/new.$kind"
old="$dir/old.$kind"
trap 'rm -f -- "$new" "$old"; rmdir -- "$dir"' EXIT
# Only pass root-owned copies matching the exact bytes verified by the app to the package manager.
cp -- "$2" "$new"
cp -- "$4" "$old"
new_hash=$(sha256sum "$new")
old_hash=$(sha256sum "$old")
[[ ${new_hash%% *} == "$3" && ${old_hash%% *} == "$5" ]] || exit 1

if [[ $kind == deb ]]; then
    name=$(dpkg-deb -f "$old" Package)
    expected=$(dpkg-deb -f "$old" Version)
    installed=$(dpkg-query -W -f='${Version}' "$name")
    [[ $(dpkg-deb -f "$new" Package) == "$name" ]] || exit 1
else
    name=$(rpm -qp --queryformat '%{NAME}' "$old")
    expected=$(rpm -qp --queryformat '%{VERSION}-%{RELEASE}.%{ARCH}' "$old")
    installed=$(rpm -q --queryformat '%{VERSION}-%{RELEASE}.%{ARCH}' "$name")
    [[ $(rpm -qp --queryformat '%{NAME}' "$new") == "$name" ]] || exit 1
fi
[[ -n $expected && $installed == "$expected" ]] || exit 1

umask 022
unit=clash-verge-service.service
load=$(systemctl show --property=LoadState --value "$unit")
case "$load" in
    not-found) state=absent ;;
    loaded)
        state=$(systemctl show --property=ActiveState --value "$unit")
        case "$state" in active|inactive) ;; *) exit 1 ;; esac
        startup=$(systemctl show --property=UnitFileState --value "$unit")
        case "$startup" in enabled|disabled) ;; *) exit 1 ;; esac
        gid=$(id -g "$PKEXEC_UID")
        ;;
    *) exit 1 ;;
esac

restore_service() {
    # Legacy pre-remove hooks unconditionally uninstalled the old service.
    if [[ $state == absent ]]; then
        [[ $(systemctl show --property=LoadState --value "$unit") == not-found ]]
        return
    fi
    clash-verge-service-install --prepare-install --gid "$gid" --core verge-mihomo /usr/bin/verge-mihomo || return 1
    if [[ $state == inactive ]]; then
        systemctl stop "$unit" || return 1
    fi
    # The installer enables the unit even when it was only started manually.
    if [[ $startup == disabled ]]; then
        systemctl disable "$unit" || return 1
    fi
    [[ $(systemctl show --property=UnitFileState --value "$unit") == "$startup" ]] || return 1
    [[ $(systemctl show --property=ActiveState --value "$unit") == "$state" ]]
}

if [[ $kind == deb ]]; then
    install=(dpkg -i)
    rollback=(dpkg -i)
else
    install=(rpm -U)
    rollback=(rpm -U --oldpackage --replacepkgs)
fi
if "${install[@]}" "$new" && restore_service; then
    exit 0
fi
# Do not ask for a second authorization after the previous installation was removed.
"${rollback[@]}" "$old" || exit 21
restore_service || exit 21
exit 20
