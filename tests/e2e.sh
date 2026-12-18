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
Release: 1.smech1
Summary: $3
License: MIT
BuildArch: noarch
${req:+Requires: $req}
%description
Test package $name.
%install
mkdir -p %{buildroot}/usr/share/$name
echo "$name $ver" > %{buildroot}/usr/share/$name/version
%files
/usr/share/$name/version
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
mkrpm codec-pack 1.0 "A nonfree codec pack"
cp $top/RPMS/noarch/codec-pack-1.0-*.rpm $W/codec-pack-1.0.rpm
mkrpm smechos-release 1.0 "Release files (protected)"
cp $top/RPMS/noarch/smechos-release-1.0-*.rpm $W/smechos-release-1.0.rpm
mkrpm unsigned-thing 1.0 "A package nobody signed"
cp $top/RPMS/noarch/unsigned-thing-1.0-*.rpm $W/unsigned-thing-1.0.rpm
sign $W/smechos-release-1.0.rpm $W/libfoo-1.0.rpm $W/libfoo-1.1.rpm $W/app-1.0.rpm $W/codec-pack-1.0.rpm

R=$W/repo
mkdir -p $R/rolling $R/rolling-nonfree $R/rolling-testing $R/rolling-testing-nonfree
cp $W/libfoo-1.0.rpm $W/app-1.0.rpm $W/unsigned-thing-1.0.rpm $W/smechos-release-1.0.rpm $R/rolling/
cp $W/codec-pack-1.0.rpm $R/rolling-nonfree/
cp $W/libfoo-1.1.rpm $W/app-1.0.rpm $R/rolling-testing/
cp $W/codec-pack-1.0.rpm $R/rolling-testing-nonfree/
for d in rolling rolling-nonfree rolling-testing rolling-testing-nonfree; do
  # spk expands $basearch, so each repository holds a directory per architecture.
  mkdir -p $R/$d/$(uname -m); mv $R/$d/*.rpm $R/$d/$(uname -m)/
  createrepo_c -q $R/$d/$(uname -m)
  gpg --batch --yes --detach-sign --armor -o $R/$d/$(uname -m)/repodata/repomd.xml.asc $R/$d/$(uname -m)/repodata/repomd.xml
done

cat > $W/conf.yaml <<CONF
channel: rolling
repos:
CONF
for d in rolling rolling-nonfree rolling-testing rolling-testing-nonfree; do
  ch=rolling; case $d in *testing*) ch=rolling-testing;; esac
  nf=false;   case $d in *nonfree) nf=true;; esac
  cat >> $W/conf.yaml <<CONF
  - name: $d
    baseurl: "file://$R/$d/\$basearch"
    channel: $ch
    nonfree: $nf
    gpgkey: "$W/key.asc"
CONF
done

export SPK_REPO_CONF=$W/conf.yaml SPK_ROOT=$W/root SPK_CACHE_DIR=$W/cache
mkdir -p $SPK_ROOT; rpm --root $SPK_ROOT --initdb 2>/dev/null
# rpm --root chroots, so spk runs as root here.
cat > $W/spk-wrap <<WRAP
#!/bin/bash
exec sudo -n env SPK_DEBUG=\$SPK_DEBUG SPK_REPO_CONF="\$SPK_REPO_CONF" SPK_ROOT="\$SPK_ROOT" SPK_CACHE_DIR="\$SPK_CACHE_DIR" $SPK "\$@"
WRAP
chmod +x $W/spk-wrap; SPK=$W/spk-wrap
S() { "$SPK" "$@"; }

echo "== channels and repositories"
check "channel is rolling by default" bash -c "[ \"\$($SPK channel)\" = rolling ]"
check "repo list shows four repositories" bash -c "[ \$($SPK repo list | grep -c nonfree) -eq 2 ]"

echo "== install"
check "update fetches and verifies metadata" S update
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

echo "== nonfree repository is separate and active by default"
check "a nonfree package installs" S -y install codec-pack

echo "== trust"
refuse "an unsigned package is refused" S -y install unsigned-thing
refuse "it was not installed" rpm --root $SPK_ROOT -q unsigned-thing
# Tamper with a repository: metadata that no longer matches its signature must be refused.
cp -r $R/rolling $W/tampered; sed -i 's/<revision>/<revision>9/' $W/tampered/$(uname -m)/repodata/repomd.xml
sed "s#file://$R/rolling/#file://$W/tampered/#" $W/conf.yaml > $W/conf-tampered.yaml
refuse "tampered repository metadata is refused" env SPK_REPO_CONF=$W/conf-tampered.yaml SPK_CACHE_DIR=$W/cache2 "$SPK" update

echo "== channels: testing carries the newer library"
check "switch to rolling-testing" S channel rolling-testing
check "upgrade moves to the testing build" S -y upgrade
check "libfoo is now 1.1" rpm --root $SPK_ROOT -q libfoo-1.1
check "switch back to rolling" S channel rolling

echo "== remove"
check "remove app" S -y remove app
refuse "app is gone" rpm --root $SPK_ROOT -q app
check "a protected package installs" S -y install smechos-release
refuse "protected packages cannot be removed" S -y remove smechos-release
check "and is still installed" rpm --root $SPK_ROOT -q smechos-release
check "clean empties the package cache" S clean

echo
echo "passed: $PASS, failed: $FAIL"
[ "$FAIL" -eq 0 ]
