#!/bin/bash
# Exercise the installer with shell functions only. No system commands can be found in the test PATH.
set -eu
program=$(tr -d '\r' < src-tauri/src/cmd/app_update/linux.sh)
program=${program/'export PATH=/usr/sbin:/usr/bin:/sbin:/bin'/'export PATH=/nonexistent'}
[[ $program == *'export PATH=/nonexistent'* ]]

fixture() {
    local kind=$1 state=$2 fault=$3 version=old active=$2 fixture_startup=$4
    PATH=/nonexistent
    export PKEXEC_UID=1000
    id() { echo 1000; }
    mktemp() { echo /fixture; }
    cp() { :; }
    rm() { :; }
    rmdir() { :; }
    sha256sum() { [[ $fault == tamper ]] && echo bad || echo good; }
    dpkg-deb() { [[ $3 == Package ]] && echo cv || echo old; }
    dpkg-query() { echo old; }
    package() {
        # Legacy pre-remove always uninstalled the service, including on upgrade.
        active=absent
        version=${1##*/}
        version=${version%%.*}
        echo "installed:$version"
        [[ $version == old || $fault != unpack ]]
    }
    dpkg() { package "${!#}"; }
    rpm() {
        case "$1" in
            -qp) [[ $3 == '%{NAME}' ]] && echo cv || echo old ;;
            -q) echo old ;;
            *) package "${!#}" ;;
        esac
    }
    systemctl() {
        case "$1" in
            show)
                if [[ $active == absent ]]; then echo not-found
                elif [[ "$*" == *LoadState* ]]; then echo loaded
                elif [[ "$*" == *UnitFileState* ]]; then echo "$fixture_startup"
                else echo "$active"; fi ;;
            stop) active=inactive; echo "state:$active:$fixture_startup" ;;
            disable)
                [[ $version == old || $fault != disable ]] || return 1
                fixture_startup=disabled; echo "state:$active:$fixture_startup" ;;
            *) return 1 ;;
        esac
    }
    clash-verge-service-install() {
        active=active
        fixture_startup=enabled
        echo "state:$active:$fixture_startup"
        [[ $version == old || $fault != service ]]
    }
    set -- "$kind" /new good /old good
    eval "$program"
}

for kind in deb rpm; do
    for initial in inactive:disabled active:disabled inactive:enabled active:enabled absent:none inactive:static; do
        state=${initial%:*}
        startup=${initial#*:}
        for fault in none unpack service tamper disable; do
            if [[ $fault == disable && $startup != disabled ]]; then continue; fi
            if [[ $state == absent && $fault == service ]]; then continue; fi
            set +e
            output=$(fixture "$kind" "$state" "$fault" "$startup")
            code=$?
            set -e
            if [[ $fault == tamper || $startup == static ]]; then
                [[ $code != 0 && -z $output ]]
                continue
            elif [[ $fault == none ]]; then
                [[ $code == 0 && "$output" == installed:new* && "$output" != *installed:old* ]]
            else
                [[ $code != 0 && "$output" == *installed:old* ]]
            fi
            if [[ $state == absent ]]; then
                [[ "$output" != *state:* ]]
            else
                [[ "$output" == *state:"$initial" ]] || {
                    echo "$kind $initial $fault failed: $output" >&2
                    exit 1
                }
            fi
        done
    done
done
echo "Linux package and service rollback scenarios passed"
