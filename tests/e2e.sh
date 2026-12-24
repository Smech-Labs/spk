#!/bin/bash
# End-to-end test of spk against a small local RPM repository (built with rpmbuild and createrepo_c),
# installing into a throwaway SPK_ROOT. Needs: rpm-build, createrepo_c, gnupg2, rpm-sign.
# Usage: tests/e2e.sh [path-to-spk]   (default: target/release/spk)
set -u
SPK=$(readlink -f "${1:-target/release/spk}")
W=$(mktemp -d /tmp/spk-e2e.XXXXXX)
trap 'sudo -n rm -rf "$W"' EXIT
export GNUPGHOME=$W/gnupg; mkdir -p "$GNUPGHOME"; chmod 700 "$GNUPGHOME"
PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "  ok   $*"; }
bad() { FAIL=$((FAIL+1)); echo "  FAIL $*"; }
check() { local what=$1; shift; local o; if o=$("$@" 2>&1); then PASS=$((PASS+1)); echo "  ok   $what"; else FAIL=$((FAIL+1)); echo "  FAIL $what"; echo "$o" | tail -4 | sed "s/^/         /"; fi; }
refuse() { local what=$1; shift; if "$@" >/dev/null 2>&1; then bad "$what (it was allowed)"; else ok "$what"; fi; }

echo "== keys"
gpg --batch --pinentry-mode loopback --passphrase '' --quick-generate-key "Spk Test <test@example.invalid>" rsa2048 sign never >/dev/null 2>&1 || { echo "cannot make a test key"; exit 2; }
gpg --armor --export > "$W/key.asc"
gpg --batch --pinentry-mode loopback --passphrase '' --quick-generate-key "Other <other@example.invalid>" rsa2048 sign never >/dev/null 2>&1

mkrpm() { # name version summary [requires] [post]
  local name=$1 ver=$2 req=${4:-} post=${5:-}
  local top=$W/rpmbuild; mkdir -p "$top"/{SPECS,BUILD,RPMS,SRPMS,SOURCES}
  cat > "$top/SPECS/$name.spec" <<SPEC
Name: $name
Version: $ver
Release: ${REL:-1.smech1}
${EPOCH:+Epoch: $EPOCH}
${EXTRA:+$EXTRA}
Summary: $3
License: MIT
BuildArch: noarch
${req:+Requires: $req}
%description
Test package $name.
%install
mkdir -p %{buildroot}/usr/share/$name${VERDIR:+/$ver}
echo "$name $ver" > %{buildroot}/usr/share/$name${VERDIR:+/$ver}/version
%files
/usr/share/$name${VERDIR:+/$ver}/version
${post:+%post -p <lua>}
${post:+$post}
SPEC
  rpmbuild --define "_topdir $top" -bb "$top/SPECS/$name.spec" >/dev/null 2>&1 || { echo "rpmbuild failed for $name"; exit 2; }
}
sign() { rpmsign --define "_gpg_name Spk Test" --define "_gpg_path $GNUPGHOME" --addsign "$@" >/dev/null 2>&1; }

echo "== repositories"
top=$W/rpmbuild
mkrpm libfoo 1.0 "A test library"
cp $top/RPMS/noarch/libfoo-1.0-*.rpm $W/libfoo-1.0.rpm
mkrpm app 1.0 "A test application" "libfoo >= 1.0" 'io.open("/usr/share/app/post-ran", "w"):write("configured\n")'
cp $top/RPMS/noarch/app-1.0-*.rpm $W/app-1.0.rpm
mkrpm libfoo 1.1 "A test library"
cp $top/RPMS/noarch/libfoo-1.1-*.rpm $W/libfoo-1.1.rpm
EXTRA="Provides: system-release" mkrpm distro-release 1.0 "Release files (protected)"
cp $top/RPMS/noarch/distro-release-1.0-*.rpm $W/distro-release-1.0.rpm
mkrpm tool-a 1.0 "Tool A"
cp $top/RPMS/noarch/tool-a-1.0-*.rpm $W/tool-a-1.0.rpm
mkrpm tool-b 1.0 "Tool B"
cp $top/RPMS/noarch/tool-b-1.0-*.rpm $W/tool-b-1.0.rpm
mkrpm unsigned-thing 1.0 "A package nobody signed"
cp $top/RPMS/noarch/unsigned-thing-1.0-*.rpm $W/unsigned-thing-1.0.rpm
sign $W/distro-release-1.0.rpm $W/libfoo-1.0.rpm $W/libfoo-1.1.rpm $W/app-1.0.rpm $W/tool-a-1.0.rpm $W/tool-b-1.0.rpm

mkdir -p $W/icons-src/64x64 && printf 'png' > $W/icons-src/64x64/app.png && tar -czf $W/icons.tar.gz -C $W/icons-src .
cat > $W/catalog.xml <<'XML'
<?xml version="1.0" encoding="UTF-8"?>
<components version="0.16" origin="spk-e2e">
  <component type="desktop-application">
    <id>org.example.app</id>
    <name>Test application</name>
    <summary>An application in the catalog</summary>
    <pkgname>app</pkgname>
    <icon type="cached" width="64" height="64">app.png</icon>
  </component>
</components>
XML
gzip -kf $W/catalog.xml
R=$W/repo
mkdir -p $R/rolling $R/rolling-testing
cp $W/libfoo-1.0.rpm $W/app-1.0.rpm $W/tool-a-1.0.rpm $W/tool-b-1.0.rpm $W/unsigned-thing-1.0.rpm $W/distro-release-1.0.rpm $R/rolling/
cp $W/libfoo-1.1.rpm $W/app-1.0.rpm $R/rolling-testing/
for d in rolling rolling-testing; do
  # spk expands $basearch, so each repository holds a directory per architecture.
  mkdir -p $R/$d/$(uname -m); mv $R/$d/*.rpm $R/$d/$(uname -m)/
  createrepo_c -q $R/$d/$(uname -m)
  # the AppStream catalog, as RPM repositories carry it: repomd data types appstream and appstream-icons
  modifyrepo_c --compress-type=gz --mdtype=appstream $W/catalog.xml.gz $R/$d/$(uname -m)/repodata >/dev/null
  modifyrepo_c --compress-type=gz --mdtype=appstream-icons $W/icons.tar.gz $R/$d/$(uname -m)/repodata >/dev/null
  gpg --batch --yes --detach-sign --armor -o $R/$d/$(uname -m)/repodata/repomd.xml.asc $R/$d/$(uname -m)/repodata/repomd.xml
done

mkdir -p $W/repos.d
: > $W/repos.d/smechos.repo
for d in rolling rolling-testing; do
  en=0; [ $d = rolling ] && en=1
  cat >> $W/repos.d/smechos.repo <<CONF
[$d]
name=SmechOS $d
baseurl=file://$R/$d/\$basearch
enabled=$en
gpgcheck=1
repo_gpgcheck=1
gpgkey=file://$W/key.asc

CONF
done
# a vendor-style repository in its own file, disabled
cat > $W/repos.d/vendor.repo <<CONF
[vendor]
name=A vendor repository
baseurl=https://vendor.invalid/rpm/\$basearch
enabled=0
gpgcheck=1
CONF

export SPK_REPO_DIR=$W/repos.d SPK_ROOT=$W/root SPK_CACHE_DIR=$W/cache
mkdir -p $SPK_ROOT; rpm --root $SPK_ROOT --initdb 2>/dev/null
# rpm --root chroots, so spk runs as root here.
cat > $W/spk-wrap <<WRAP
#!/bin/bash
exec sudo -n env SPK_DEBUG=\$SPK_DEBUG SPK_REPO_DIR="\$SPK_REPO_DIR" SPK_ROOT="\$SPK_ROOT" SPK_CACHE_DIR="\$SPK_CACHE_DIR" SPK_RUNNING_KERNEL="\$SPK_RUNNING_KERNEL" $SPK "\$@"
WRAP
chmod +x $W/spk-wrap; SPK=$W/spk-wrap
S() { "$SPK" "$@"; }

echo "== repositories"
check "repo list shows both repositories" bash -c "$SPK repo list | grep -q rolling-testing"
check "repo list shows a repository from another .repo file" bash -c "$SPK repo list | grep -q vendor"
check "enable edits that repo file" S repo enable vendor
check "the file says enabled=1" grep -q "^enabled=1" $W/repos.d/vendor.repo
check "disable it again" S repo disable vendor

echo "== install"
check "update fetches and verifies metadata" S update
check "update installs the AppStream catalog" test -s $SPK_ROOT/var/cache/swcatalog/xml/spk-rolling.xml.gz && gzip -t $SPK_ROOT/var/cache/swcatalog/xml/spk-rolling.xml.gz
check "and its icons under the catalog origin" test -f $SPK_ROOT/var/cache/swcatalog/icons/spk-e2e/64x64/app.png
check "search finds a package by summary" bash -c "$SPK search 'test application' | grep -q '^app\.'"
check "info shows the license" bash -c "$SPK info app | grep -q 'License:     MIT'"
check "dry run changes nothing" S -n install app
refuse "dry run left the system untouched" rpm --root $SPK_ROOT -q app
check "install app pulls libfoo in" S -y install app
check "app is installed" rpm --root $SPK_ROOT -q app
check "its dependency is installed" rpm --root $SPK_ROOT -q libfoo-1.0
check "the scriptlet ran" test -f $SPK_ROOT/usr/share/app/post-ran
S() { "$SPK" "$@"; }
check "installing again is a no-op" bash -c "$SPK -y install app | grep -q 'Nothing to do'"
check "list shows installed packages" bash -c "$SPK list | grep -q '^app-1.0'"

echo "== trust"
refuse "an unsigned package is refused" S -y install unsigned-thing
refuse "it was not installed" rpm --root $SPK_ROOT -q unsigned-thing
# Tamper with a repository: metadata that no longer matches its signature must be refused.
cp -r $R/rolling $W/tampered; sed -i 's/<revision>/<revision>9/' $W/tampered/$(uname -m)/repodata/repomd.xml
mkdir -p $W/repos-tampered; sed "s#file://$R/rolling/#file://$W/tampered/#" $W/repos.d/smechos.repo > $W/repos-tampered/smechos.repo
refuse "tampered repository metadata is refused" env SPK_REPO_DIR=$W/repos-tampered SPK_CACHE_DIR=$W/cache2 "$SPK" update

echo "== switching repositories: testing carries the newer library"
check "--enablerepo applies for one run" bash -c "$SPK --enablerepo=vendor repo list | grep vendor | grep -q active"
refuse "an unknown repository id is refused" S --enablerepo=nope repo list
check "disable rolling" S repo disable rolling
check "enable rolling-testing" S repo enable rolling-testing
check "upgrade moves to the testing build" S -y upgrade
check "libfoo is now 1.1" rpm --root $SPK_ROOT -q libfoo-1.1
check "switch back: enable rolling" S repo enable rolling
check "switch back: disable rolling-testing" S repo disable rolling-testing

echo "== several packages at once, versions and downgrades"
refuse "an unknown name fails the whole command" S -y install tool-a nope
refuse "and nothing was installed" rpm --root $SPK_ROOT -q tool-a
check "two packages install in one command" S -y install tool-a tool-b
check "both are installed" rpm --root $SPK_ROOT -q tool-a tool-b
check "upgrade leaves a newer installed package alone" S -y upgrade
check "libfoo is still 1.1" rpm --root $SPK_ROOT -q libfoo-1.1
check "distro-sync downgrades to what the repositories offer" S -y distro-sync
check "libfoo is 1.0 again" rpm --root $SPK_ROOT -q libfoo-1.0
check "enable rolling-testing again" S repo enable rolling-testing
check "install libfoo-1.1 by version" S -y install libfoo-1.1
check "libfoo is 1.1" rpm --root $SPK_ROOT -q libfoo-1.1
check "downgrade moves to the next older version" S -y downgrade libfoo
check "libfoo is 1.0" rpm --root $SPK_ROOT -q libfoo-1.0
check "install libfoo-1.1-1 by name-version-release" bash -c "$SPK -y install libfoo-1.1-1.smech1 || $SPK -y install libfoo-1.1-1"
check "install an older version explicitly" S -y install libfoo-1.0
refuse "downgrade with nothing older is refused" S -y downgrade tool-a
check "--only-repo leaves just that repository active" bash -c "$SPK --only-repo=rolling repo list | grep -c active | grep -qx 1"
refuse "--only-repo with an unknown id is refused" S --only-repo=nope repo list
check "a solve against rolling-testing alone upgrades libfoo" S -y --only-repo=rolling-testing upgrade libfoo
check "libfoo is 1.1 from the testing repository" rpm --root $SPK_ROOT -q libfoo-1.1
check "distro-sync against rolling alone goes back (the snapshot case)" S -y --only-repo=rolling distro-sync
check "libfoo is 1.0 again after the single-repository sync" rpm --root $SPK_ROOT -q libfoo-1.0
check "--allowerasing is accepted" S -n --allowerasing upgrade
check "disable rolling-testing" S repo disable rolling-testing

echo "== distro-sync in depth: epochs, Evert, migration, vendor, obsoletes"
R2=$W/repo2; P=$(uname -m)
for d in snap live fed smech; do mkdir -p $R2/$d/$P; done
EPOCH=1 mkrpm ev-a 0.9 "ev-a with a higher epoch"; cp $top/RPMS/noarch/ev-a-0.9-*.rpm $R2/live/$P/
mkrpm ev-a 1.0 "ev-a good"; cp $top/RPMS/noarch/ev-a-1.0-*.rpm $R2/snap/$P/
mkrpm ev-b 1.0 "ev-b good"; cp $top/RPMS/noarch/ev-b-1.0-*.rpm $R2/live/$P/
mkrpm ev-b 2.0 "ev-b bad build"; cp $top/RPMS/noarch/ev-b-2.0-*.rpm $R2/live/$P/ ; cp $top/RPMS/noarch/ev-b-2.0-*.rpm $W/ev-b-2.0.rpm
REL=1.fc46 mkrpm mig 1.0 "migration test, Fedora build"; cp $top/RPMS/noarch/mig-1.0-1.fc46.noarch.rpm $W/mig-1.0-1.fc46.rpm
mkrpm mig 1.0 "migration test, SmechOS build"; cp $top/RPMS/noarch/mig-1.0-1.smech1.noarch.rpm $R2/smech/$P/
EXTRA="Vendor: Fedora Project" mkrpm ven 1.0 "vendor test, Fedora"; cp $top/RPMS/noarch/ven-1.0-*.rpm $W/ven-1.0-fed.rpm
REL=2.smech1 EXTRA="Vendor: SmechOS" mkrpm ven 1.0 "vendor test, SmechOS"; cp $top/RPMS/noarch/ven-1.0-2.smech1.noarch.rpm $R2/smech/$P/
mkrpm oldrel 1.0 "an old package"; cp $top/RPMS/noarch/oldrel-1.0-*.rpm $W/oldrel-1.0.rpm
EXTRA="Obsoletes: oldrel < 2" mkrpm newrel 1.0 "replaces oldrel"; cp $top/RPMS/noarch/newrel-1.0-*.rpm $R2/smech/$P/
for d in snap live smech; do createrepo_c -q $R2/$d/$P; done
printf "evert: 20261219\nreason: ev-b 2.0 is broken\nban: ev-b-2.0-1.smech1.noarch\n" > $W/evert.txt
modifyrepo_c --compress-type=gz --mdtype=evert $W/evert.txt $R2/live/$P/repodata >/dev/null
mkdir -p $W/repos2.d; : > $W/repos2.d/x.repo
for d in snap live smech; do printf "[%s]\nname=%s\nbaseurl=file://%s/%s/\$basearch\nenabled=1\ngpgcheck=0\n\n" $d $d $R2 $d >> $W/repos2.d/x.repo; done
mkdir -p $W/root2; rpm --root $W/root2 --initdb 2>/dev/null
S2() { SPK_ROOT=$W/root2 SPK_REPO_DIR=$W/repos2.d SPK_CACHE_DIR=$W/cache3 "$SPK" "$@"; }
sudo -n rpm --root $W/root2 -i --nodeps --nosignature $R2/live/$P/ev-a-0.9-*.rpm $W/ev-b-2.0.rpm $W/mig-1.0-1.fc46.rpm $W/ven-1.0-fed.rpm $W/oldrel-1.0.rpm || ls -la $W/*.rpm
check "setup: the installed system has epoch 1 ev-a, the bad ev-b, Fedora mig, Fedora ven and oldrel" rpm --root $W/root2 -q ev-a-0.9 ev-b-2.0 mig ven oldrel
check "the Evert marker is announced and banned builds are withdrawn" bash -c "SPK_ROOT=$W/root2 SPK_REPO_DIR=$W/repos2.d SPK_CACHE_DIR=$W/cache3 $SPK -n upgrade 2>&1 | grep -q \"announces an Evert\""
check "upgrade during an Evert runs as a distro-sync and says so" bash -c "SPK_ROOT=$W/root2 SPK_REPO_DIR=$W/repos2.d SPK_CACHE_DIR=$W/cache3 $SPK -n upgrade 2>&1 | grep -q \"as a distro-sync\""
check "the banned ev-b 2.0 goes back to 1.0" bash -c "SPK_ROOT=$W/root2 SPK_REPO_DIR=$W/repos2.d SPK_CACHE_DIR=$W/cache3 $SPK -n upgrade 2>&1 | grep -E \"Downgrading|ev-b\" | grep -q ev-b"
S2 -y --disablerepo=snap upgrade >/dev/null 2>&1
check "after the Evert upgrade ev-b is 1.0" rpm --root $W/root2 -q ev-b-1.0
refuse "a banned build cannot be installed by name" S2 -y install ev-b-2.0
check "migration: the Fedora build is replaced by the SmechOS build of the same version" bash -c "rpm --root $W/root2 -q --qf %{RELEASE} mig | grep -q smech1"
check "a vendor change (Fedora to SmechOS) is accepted" bash -c "rpm --root $W/root2 -q --qf %{VENDOR} ven | grep -q SmechOS"
check "an obsoleted package is replaced" bash -c "rpm --root $W/root2 -q newrel && ! rpm --root $W/root2 -q oldrel"
check "only-repo against a snapshot downgrades across an epoch" S2 -y --only-repo=snap distro-sync ev-a
check "ev-a is 1.0 (epoch 0) from the snapshot" rpm --root $W/root2 -q ev-a-1.0
check "a named distro-sync of several packages works" S2 -y distro-sync mig ven ev-b
sudo -n rpm --root $W/root2 -e --nodeps ev-a 2>/dev/null; sudo -n rpm --root $W/root2 -i --nodeps --nosignature $R2/live/$P/ev-a-0.9-*.rpm 2>/dev/null
check "warning when another enabled repository still offers a higher epoch" bash -c "SPK_ROOT=$W/root2 SPK_REPO_DIR=$W/repos2.d SPK_CACHE_DIR=$W/cache3 $SPK -n --only-repo=snap distro-sync ev-a 2>&1 | grep -q \"still offers ev-a-1:0.9\""
check "the same warning is a JSON event" bash -c "SPK_ROOT=$W/root2 SPK_REPO_DIR=$W/repos2.d SPK_CACHE_DIR=$W/cache3 $SPK --json -n --only-repo=snap distro-sync ev-a 2>&1 | grep -q higher-epoch"

echo "== protected packages come from the system, not from a built-in distribution name"
mkdir -p $W/root2/etc/dnf/protected.d; printf "# kept\nnewrel\n" > $W/root2/etc/dnf/protected.d/test.conf
refuse "a package listed in protected.d cannot be removed" S2 -y remove newrel
check "it is still installed" rpm --root $W/root2 -q newrel

echo "== releasever, metalink, mirrorlist"
R3=$W/repo3; mkdir -p $R3/7/os $W/repos3.d $W/root3; rpm --root $W/root3 --initdb 2>/dev/null
mkrpm mir 1.0 "a package behind mirrors"; cp $top/RPMS/noarch/mir-1.0-*.rpm $R3/7/os/; createrepo_c -q $R3/7/os
EXTRA="Provides: system-release, system-release(releasever) = 7" mkrpm distro-release 9.4 "a release package with its own releasever"
sudo -n rpm --root $W/root3 -i --nodeps --nosignature $top/RPMS/noarch/distro-release-9.4-*.rpm
S3() { SPK_ROOT=$W/root3 SPK_REPO_DIR=$W/repos3.d SPK_CACHE_DIR=$W/cache4 "$SPK" "$@"; }
conf() { printf "[m]\n%b\ngpgcheck=0\n" "$1" > $W/repos3.d/m.repo; sudo -n rm -rf $W/cache4; }
conf "baseurl=file://$R3/\$releasever/os"
check "\$releasever comes from system-release(releasever), not the package version" S3 -n install mir
conf "baseurl=file://$R3/\$releasever_missing file://$R3/7/os"
check "a second baseurl is tried when the first fails" S3 -n install mir
conf "baseurl=file://$R3/\$releasever/os"
refuse "--releasever overrides it" S3 --releasever=8 -n install mir
printf "# mirrors\nfile://$W/nowhere\nfile://$R3/7/os\n" > $W/mirrorlist
conf "mirrorlist=file://$W/mirrorlist"
check "a mirrorlist is followed, past a dead mirror" S3 -y install mir
check "the package was installed from the mirror" rpm --root $W/root3 -q mir
check "the chosen mirror is remembered for --cached" S3 -C search mirrors
SUM=$(sha256sum $R3/7/os/repodata/repomd.xml | cut -d' ' -f1)
metalink() { printf '<metalink><file name="repomd.xml"><verification><hash type="sha256">%s</hash></verification><resources><url protocol="file" preference="100">file://%s/repodata/repomd.xml</url></resources></file></metalink>' "$1" "$R3/7/os" > $W/metalink; }
metalink $SUM; conf "metalink=file://$W/metalink"
check "a metalink is followed" S3 update
metalink 0000000000000000000000000000000000000000000000000000000000000000; conf "metalink=file://$W/metalink"
refuse "a repomd.xml that does not match the metalink is refused" S3 update

echo "== install-only packages (kernels)"
R4=$W/repo4; mkdir -p $R4 $W/repos4.d $W/root4; rpm --root $W/root4 --initdb 2>/dev/null
kernel() { VERDIR=1 EXTRA="Provides: installonlypkg(kernel)" mkrpm kernel-core $1 "a kernel"; cp $top/RPMS/noarch/kernel-core-$1-*.rpm $R4/; createrepo_c -q $R4; }
printf "[k]\nbaseurl=file://$R4\ngpgcheck=0\n" > $W/repos4.d/k.repo
S4() { SPK_RUNNING_KERNEL=${RUNNING:-} SPK_ROOT=$W/root4 SPK_REPO_DIR=$W/repos4.d SPK_CACHE_DIR=$W/cache5 "$SPK" "$@"; }
count() { rpm --root $W/root4 -q kernel-core | grep -c '^kernel-core-'; }
kernel 1.0; check "a kernel installs" S4 -y install kernel-core
kernel 2.0; check "upgrade adds the new kernel" S4 -y upgrade
check "and keeps the old one" bash -c "[ $(count) = 2 ]"
kernel 3.0; S4 -y upgrade >/dev/null 2>&1
kernel 4.0; S4 -y upgrade >/dev/null 2>&1
check "three are kept (installonly_limit)" bash -c "[ $(count) = 3 ]"
refuse "the oldest one is the one removed" rpm --root $W/root4 -q kernel-core-1.0
kernel 5.0
RUNNING=2.0-1.smech1.noarch S4 -y upgrade >/dev/null 2>&1
check "the running kernel is not trimmed away" rpm --root $W/root4 -q kernel-core-2.0
check "the next oldest went instead" bash -c "! rpm --root $W/root4 -q kernel-core-3.0 && rpm --root $W/root4 -q kernel-core-5.0"
RUNNING=3.0-9.other.noarch
check "another release is not taken for the running kernel" S4 -n remove kernel-core
RUNNING=4.0-1.smech1.noarch
refuse "removing the running kernel is refused" S4 -y remove kernel-core
check "and it is still installed" rpm --root $W/root4 -q kernel-core-4.0
unset RUNNING

echo "== a freshly built root"
sudo -n rm -rf $W/root4/var/lib/rpm; sudo -n mkdir -p $W/root4/var/lib/rpm
check "an empty /var/lib/rpm does not hide the installed packages" bash -c "SPK_ROOT=$W/root4 SPK_REPO_DIR=$W/repos4.d SPK_CACHE_DIR=$W/cache5 $SPK -n remove kernel-core | grep -q Removing"

echo "== json interface (for Discover and other front ends)"
J() { python3 -c "$1"; }
check "search --json is a JSON array with the package" bash -c "$SPK --json search library | python3 -c \"import json,sys; d=json.load(sys.stdin); assert any(p['name']=='libfoo' for p in d)\""
check "info --json describes a package" bash -c "$SPK --json info libfoo | python3 -c \"import json,sys; d=json.load(sys.stdin); assert d[0]['name']=='libfoo' and 'summary' in d[0]\""
check "list installed --json shows installed packages" bash -c "$SPK --json list installed | python3 -c \"import json,sys; d=json.load(sys.stdin); assert any(p['name']=='tool-a' and p['installed'] for p in d)\""
check "list available --json is an array" bash -c "$SPK --json list available | python3 -c \"import json,sys; assert isinstance(json.load(sys.stdin), list)\""
check "list updates --json is an array" bash -c "$SPK --json list updates | python3 -c \"import json,sys; assert isinstance(json.load(sys.stdin), list)\""
check "repo list --json has the ids" bash -c "$SPK --json repo list | python3 -c \"import json,sys; d=json.load(sys.stdin); assert {'rolling','rolling-testing','vendor'} <= {r['id'] for r in d}\""
check "remove --json streams events and ends with done" bash -c "$SPK --json -y remove tool-a > $W/ev-remove.txt && python3 -c \"import json; e=[json.loads(l) for l in open('$W/ev-remove.txt')]; assert e[0]['event']=='plan' and e[-1]['event']=='done'\""
check "install --json streams plan, downloads, applying, done" bash -c "$SPK --json -y install tool-a > $W/ev-install.txt && python3 -c \"import json; e=[json.loads(l) for l in open('$W/ev-install.txt')]; k=[x['event'] for x in e]; assert k[0]=='plan' and 'downloaded' in k and 'applying' in k and k[-1]=='done', k\""
check "rpm's own output stays out of the JSON lines" bash -c "[ \$(grep -vc '^{' $W/ev-install.txt) -eq 0 ]"
refuse "an unknown package gives an error event and a failing exit code" bash -c "$SPK --json -y install nope > $W/ev-err.txt"
check "the error event is JSON" bash -c "python3 -c \"import json; e=[json.loads(l) for l in open('$W/ev-err.txt')]; assert e[-1]['event']=='error' and e[-1]['message']\""
check "remove tool-b to test the --json guard" S -y remove tool-b
refuse "--json without -y or -n refuses to change anything" bash -c "$SPK --json install tool-b >/dev/null 2>&1 </dev/null"
refuse "and tool-b was not installed" rpm --root $SPK_ROOT -q tool-b

echo "== remove"
check "remove app" S -y remove app
refuse "app is gone" rpm --root $SPK_ROOT -q app
check "a protected package installs" S -y install distro-release
refuse "protected packages cannot be removed" S -y remove distro-release
check "and is still installed" rpm --root $SPK_ROOT -q distro-release
check "clean empties the package cache" S clean

echo
echo "passed: $PASS, failed: $FAIL"
[ "$FAIL" -eq 0 ]
