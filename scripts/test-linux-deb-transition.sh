#!/bin/sh
# Exercise the package ownership transition in an isolated dpkg database.
set -eu
test -f /.dockerenv
work=$(mktemp -d)
packages=$work/packages
mkdir -p "$packages"
architecture=$(dpkg --print-architecture)

package() {
    name=$1 version=$2 owns_tools=$3
    stage=$work/$name-$version
    mkdir -p "$stage/DEBIAN" "$stage/usr/bin"
    cat > "$stage/DEBIAN/control" <<EOF
Package: $name
Version: $version
Architecture: $architecture
Maintainer: BitNet Fixture <fixture@example.test>
Description: BitNet DEB ownership fixture
EOF
    if [ "$name" = bitnet-gui ]; then
        printf 'Depends: bitnet-core (= %s)\n' "$version" >> "$stage/DEBIAN/control"
    elif [ "$version" = 0.2.8 ]; then
        printf 'Breaks: bitnet-gui (<< 0.2.8)\nReplaces: bitnet-gui (<< 0.2.8)\n' >> "$stage/DEBIAN/control"
    fi
    if [ "$owns_tools" = yes ]; then
        printf 'fixture TUI\n' > "$stage/usr/bin/bitnet-tui"
        printf 'fixture Web\n' > "$stage/usr/bin/bitnet-web"
    fi
    dpkg-deb --build "$stage" "$packages/${name}_$version.deb" >/dev/null
}

install_pair() {
    dpkg --root="$1" --auto-deconfigure --install "$packages/bitnet-core_$2.deb" "$packages/bitnet-gui_$2.deb" >/dev/null
}

assert_owner() {
    for tool in bitnet-tui bitnet-web; do
        owner=$(dpkg-query --admindir="$1/var/lib/dpkg" --search "/usr/bin/$tool")
        test "$owner" = "$2: /usr/bin/$tool"
        test -f "$1/usr/bin/$tool"
    done
}

package bitnet-core 0.2.7 no
package bitnet-gui 0.2.7 yes
package bitnet-core 0.2.8 yes
package bitnet-gui 0.2.8 no

installed=$work/installed
mkdir -p "$installed/var/lib/dpkg" "$installed/var/lib/bitnet"
printf 'credential database fixture\n' > "$installed/var/lib/bitnet/accounts.enc"
printf 'credential master key fixture\n' > "$installed/var/lib/bitnet/master.key"
sha256sum "$installed/var/lib/bitnet/accounts.enc" "$installed/var/lib/bitnet/master.key" > "$work/data.sha256"
install_pair "$installed" 0.2.7
assert_owner "$installed" bitnet-gui

cp -a "$installed" "$work/without-auto-deconfigure"
if dpkg --root="$work/without-auto-deconfigure" --install "$packages/bitnet-core_0.2.8.deb" "$packages/bitnet-gui_0.2.8.deb" > "$work/rejected" 2>&1; then
    echo 'Expected the old dpkg transaction to reject the installed GUI conflict' >&2
    exit 1
fi
grep -F 'bitnet-core breaks bitnet-gui' "$work/rejected" >/dev/null

install_pair "$installed" 0.2.8
assert_owner "$installed" bitnet-core
install_pair "$installed" 0.2.7
assert_owner "$installed" bitnet-gui
install_pair "$installed" 0.2.8
dpkg --root="$installed" --remove bitnet-gui >/dev/null
assert_owner "$installed" bitnet-core
sha256sum --check --status "$work/data.sha256"
dpkg --compare-versions 0.2.7 lt '0.2.8~legacy1'
dpkg --compare-versions '0.2.8~legacy1' lt 0.2.8
echo 'DEB paired migration, rollback, ownership and preserved data verified'

test ! -d /run/systemd/system
test ! -e /etc/bitnet
test ! -L /etc/bitnet
test ! -e /usr/bin/bitnet-engine
install -d /usr/libexec/bitnet /usr/lib/bitnet/templates /lib/systemd/system
install -m 0644 /installer/bitnet.service /usr/lib/bitnet/templates/bitnet.service
install -m 0644 /installer/bitnet.service /lib/systemd/system/bitnet.service
printf '#!/bin/sh\nexit 99\n' > "$work/fixture-executable"
install -m 0755 "$work/fixture-executable" /usr/bin/bitnet-engine
if sh /installer/postinst configure > "$work/install-rejected" 2>&1; then
    echo 'Expected configure to reject a missing credential helper' >&2
    exit 1
fi
grep -F 'bitnet-credential-helper' "$work/install-rejected" >/dev/null
test ! -e /etc/bitnet
install -m 0755 "$work/fixture-executable" /usr/libexec/bitnet/bitnet-credential-helper
sh /installer/postinst configure
master=/etc/bitnet/masterkey
test "$(stat -c '%u:%g:%a:%s:%h' "$master")" = '0:0:600:32:1'
sha256sum "$master" > "$work/master.sha256"

ln "$master" /etc/bitnet/.masterkey.Abcdef01
install -m 0600 /dev/null /etc/bitnet/.masterkey.Abcdef02
sh /installer/postinst configure 0.2.7
test ! -e /etc/bitnet/.masterkey.Abcdef01
test ! -e /etc/bitnet/.masterkey.Abcdef02
test "$(stat -c %h "$master")" = 1
sha256sum --check --status "$work/master.sha256"
printf '\n# changed packaged unit\n' >> /lib/systemd/system/bitnet.service
if sh /installer/postinst configure 0.2.7 > "$work/install-rejected" 2>&1; then
    echo 'Expected configure to reject a changed packaged unit' >&2
    exit 1
fi
grep -F 'differs from its installed template' "$work/install-rejected" >/dev/null
sha256sum --check --status "$work/master.sha256"
echo 'DEB configure preflight, interrupted key cleanup and unchanged masterkey verified'
