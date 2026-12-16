# spk -- Smech Package Keeper

`spk` is SmechOS's own package manager. It fetches pre-built packages
from one or more configured repos and extracts them into the target root
-- no Gentoo/Portage, no Flatpak, nothing borrowed from another distro's
package format.

Current development version: 2.6.2. See [CHANGELOG.md](CHANGELOG.md).

## Commands

```
spk install <pkg>... [-y] [-n]       Plan, download, verify and install repository packages
spk install --local-package <path> [-y]   Install a local .spkg file (the ONLY way to install
                                      from disk -- a bare path passed to 'install' is
                                      rejected on purpose, see ".spkg format" below)
spk local-package-repo <folder>      Point 'install <name>' at a local folder of .spkg
                                      files too, at priority 1 (highest)
spk remove <pkg>... [-y] [--force]      Uninstall a package. Refuses if another installed
                                      package still depends on it (--force overrides).
                                      Never deletes a file another installed package
                                      also owns.
spk list [--upgradable|--available|--auto|--manual|--held]
                                      Show installed packages (or the filtered set)
spk update                           Check every repo's index; count upgradable packages
spk upgrade [pkg...] [-y] [-n]       Upgrade packages with a newer version. -n/--dry-run
                                      only lists them. Held packages are skipped, and
                                      files the old version had but the new one dropped
                                      are deleted (unless another package owns them).
spk reinstall <pkg>... [-y]               Fetch and install the same package again
spk autoremove [-y] [-n]             Remove packages that were installed only as
                                      dependencies and that nothing needs any more
spk search <term>...                 Search installed and published packages (all terms)
spk info <pkg>                       Versions, explicit/dependency status, dependencies,
                                      what needs it
spk files <pkg>                      List the files an installed package owns
spk owns <path>                      Which installed package owns a file
spk provides <name>                  Which packages provide a name (including virtual ones)
spk mark-manual|mark-auto <pkg>      Change whether autoremove may remove a package
spk hold|unhold <pkg>                Keep a package at its version during upgrade
spk verify [pkg...] [-v]             Check that every file in the records is on disk
spk check                            Report unmet dependencies and conflicts
spk history                          The install/remove/upgrade log
spk download <pkg>...                Save .spkg files without installing
spk clean                            Delete leftover partial downloads
spk repo list|add|remove             Show or change the configured repos (add takes
                                      --priority N and --key /path/key.pub)
spk depends <pkg>                    Show a package's dependency tree
spk system-upgrade [-y] [-n]         Upgrade all installed packages in one transaction
spk version                          Show version, license and project information
spk packagekit-backend               Run the PackageKit script backend
spk help                             Show usage
```

### Day-to-day package management

`install`, `remove`, and `system-upgrade` show one combined plan and then ask
`Continue? [y/N]`. Enter declines without modifying the installed system or
creating a download cache. Use `-y`/`--yes` to authorize unattended changes,
or `-n`/`--dry-run` to show the plan without acting. `install` ignores duplicate
names, lists already-installed requested packages, and reports all unknown
names before any package download.

For installs and upgrades, libsolv first resolves the full transaction. spk
then downloads packages in parallel to `/var/cache/spk/archives/` under the
target root (override with `SPK_CACHE_DIR`), resumes incomplete downloads when
possible, and checks every archive before unpacking anything into the target.
No package state changes if a download fails; cached data may remain for retry.
The install stage is not an atomic filesystem transaction: disk errors, failing
hooks, or an interrupted apply can still leave partial changes. TTY output
updates one progress line per stage; redirected output uses plain log lines.

`install` marks the packages you name as explicitly installed and everything
it pulls in as a dependency (`[auto]` in `spk list`). `autoremove` only ever
removes dependency-marked packages that no explicitly installed package still
needs, so everything already in an image (which has no marks) is left alone.
The marks, the hold list and the history live next to the installed-package
records, under `/var/lib/spk/` (`auto-installed`, `held`, `history.log`).

Not here yet: transaction rollback (`history` is a log, not an undo), package
groups, configuration-file tracking (so `purge` is the same as `remove`),
file checksums in the records (so `verify` finds missing files, not changed
ones), and a local copy of the repo index (indexes are read on demand, so
`update` verifies them rather than downloading them).

`system-install`/`userland-install`/`entire-system-upgrade` still work as
deprecated aliases for `install`/`system-upgrade` (v1.x compat), printing
a one-line notice pointing at the current name.

## .spkg format

A `.spkg` is a plain (uncompressed) outer `tar` containing exactly two
members, deb-style:

```
foo-1.2.3.spkg
├── control.tar.xz   metadata: a `control` key:value file, plus optional
│                     preinst/postinst/prerm/postrm executable scripts
└── data.tar.xz       payload -- paths relative to the install root
```

`control` file schema (deliberately its own flat `key: value` format,
not YAML -- unlike `spk-repo-conf.yaml` below, which *is* real YAML, this
one stays hand-parsed on purpose: the schema is small, fixed, and
entirely spk's own, so there's no reason to drag a YAML parser through
every `.spkg` build and install just to read five known keys):

```
name: kcoreaddons
version: 6.24.0
architecture: x86_64
depends: qt6-base
description: KDE Frameworks - KCoreAddons module
```

For repository installs, `index.meta` must contain a SHA-256 pin for each
selected package. Use `size` for archive bytes and `installed-size` for
installed KiB. When size fields are absent, the plan reports the unknown
portion rather than treating it as zero. Repository installs don't fall back
to unindexed packages or legacy `.tar.xz` bundles. For example:

```
name: foo
version: 1.2.3
depends: libfoo (>= 1.2)
size: 10240
installed-size: 8
sha256: <64 hexadecimal characters>
```

The SHA-256 value protects the transaction against corruption; use signed
indexes to authenticate the checksums themselves. A path passed explicitly
with `--local-package` is trusted as operator input and verified against its
own staged copy; any repository dependencies still require index checksums.

### Why `--local-package` is required, not auto-detected

Most package managers auto-detect a local file (`apt install ./foo.deb`,
`pacman -U ./foo.pkg.tar.zst`) by checking whether the argument looks
like a path. `spk` deliberately does the opposite: `spk install
./foo.spkg` is rejected outright with a message pointing at
`--local-package`, so "where did this package actually come from" is
always explicit in scripts and shell history, never inferred. The flag
itself is the complete signal -- a correct `--local-package` invocation
installs with no further warning.

### `local-package-repo`

`spk local-package-repo <folder>` writes that folder into
`/etc/spk-repo-conf.yaml` as a `file://` repo entry at priority 1 (checked
first). This needed no new fetch code at all: `curl` already speaks
`file://` URLs natively, so it reuses the exact same repo-iteration path
as any `https://` repo.

## Installed-package database

Every `.spkg` installation writes a record to
`/var/lib/spk/installed/<name>` (or `<root>/var/lib/spk/installed/<name>`
when installing under an alternate root, for example an image staging root):

```
name: kcoreaddons
version: 6.24.0
architecture: x86_64
depends: qt6-base
files: usr/lib/libKF6CoreAddons.so.6, usr/lib/x86_64-linux-gnu/...
```

This is what makes `list`, `depends`, and `remove` possible without
re-reading any archive:

- **`spk depends <pkg>`** — parses `control`/the installed record's
  `depends` field (`parse_depends` strips `(>= x.y.z)`-style version
  annotations; version constraints are recorded but not enforced) and
  recurses, printing a tree. Cycle-safe via a `seen` set.
- **`spk remove <pkg>`** — first calls `find_dependents()` to refuse
  removal if any other installed package still lists `<pkg>` in its own
  `depends` (override with `--force`); then diffs `<pkg>`'s file list
  against every *other* installed package's file list and only deletes
  files nothing else still owns. `-y`/`--yes` skips the confirmation
  prompt.
- **`spk list`** — just lists everything under `installed/`.

## Build requirements

- Rust + Cargo 1.89 or newer (dependency crates may require a newer toolchain)
- **Minimal Rust crate dependencies** -- `Cargo.toml` pulls in `yaml-rust2` for
  real YAML parsing (`/etc/spk-repo-conf.yaml`) and nothing else. `spk` is
  still a small, mostly static-logic binary; it shells out to system tools
  for HTTP, TLS, and archives. The native dependency solver is libsolv.

```sh
cargo build --release
# binary at target/release/spk
```

## Runtime requirements

`spk` is a thin orchestrator around a handful of system tools that must be
present in `$PATH` on whatever machine runs it:

| Tool | Used for |
|---|---|
| `curl` | Fetching `.spkg` packages from any configured repo (`https://` or `file://`) |
| `tar` | Extracting `.spkg`'s outer container + its `control.tar.xz`/`data.tar.xz` members |
| `openssl` | SHA-256 verification and Ed25519 repository verification |
| `mktemp` | Private transaction staging |
| `sudo` | Launch spk as root for normal system transactions |

No Gentoo Portage, no Flatpak, no GerritHub REST API calls -- those were
all removed. See "Architecture history" below for why.

## Where packages actually come from

Repos are read from `/etc/spk-repo-conf.yaml` (see `parse_repo_conf` /
`load_repos` in `src/main.rs`), tried in priority order (1 first; 100 is
a distinct untrusted tier, only ever used as a last resort with a loud
warning). If that file is missing or unparseable, `spk` falls back to a
single built-in default pointing at a GitHub Release:

```
repos:
  - name: smech-pkg
    url: https://pkg.smech.xyz
    priority: 1
  - name: github-releases
    url: https://github.com/Smech-Labs/SmechDeploy/releases/download/v1.0.0-packages
    priority: 10
```

### Repository directories (2.6.2+)

An optional `directory` selects a package and index directory under `url`:

```yaml
repos:
  - name: smech-rc4
    url: https://pkg.smech.xyz
    directory: spk/rc4
    priority: 1
```

SPK reads the indexes, signatures, and archives from `/spk/rc4/` for
this entry, not from the repository root. Omit `directory` for the
original flat layout. Use a distinct repo name for each enabled channel.
Directory segments may contain ASCII letters, numbers, `-`, and `_`.

### Dependency solver

spk resolves dependencies with [libsolv](https://github.com/openSUSE/libsolv),
the solver behind DNF. libsolv is a required dependency: `libsolv.so` at run
time and its development files (`libsolv-dev` / `libsolv-devel`, which include
`libsolvext`) to build. Version comparison follows dpkg rules.

libsolv is the only dependency solver. There is no unchecked resolver fallback.

### Signed repositories

A repo entry can carry the Ed25519 public key its indexes are signed with.
This is how a personal or third-party repo is trusted, the same way you add a
signing key for an APT repository:

```
require_signed: false          # true = refuse any non-file:// repo that has no key
repos:
  - name: smech
    url: https://pkg.smech.xyz
    priority: 1
    key: /etc/spk/keys/smech.pub     # PEM public key (openssl pkey -pubout)
    max_index_age_days: 14           # refuse an index older than this (default 14)
```

With a `key`, `spk` verifies the repo and **fails closed**:

* `index.meta` must have a valid `index.meta.sig` (Ed25519, raw, made with
  `openssl pkeyutl -sign -rawin` over `smechbuild-v1\nindex\nindex.meta\n<sha256>\n`;
  `smechbuild` produces this);
* the index must carry a recent `generated:` timestamp and must never be older
  than one already seen (stored under `/var/lib/spk/index-generated/`, or
  `$SPK_STATE_DIR`), which stops freeze and rollback attacks;
* every package is checked against the `sha256` the signed index pins, so a
  compromised mirror cannot swap a file;
* the dependency solver installs exactly the (repo, version) it planned;
* if a signed repo fails any of this, `spk` **stops**. It does not fall back to
  another repo or to the legacy `.tar.xz` format, because a lower-priority
  unsigned repo could otherwise serve a same-named package.

A repo with no `key` is *unsigned*: indexed archives with checksums still work (with a warning for
non-`file://` repos) unless `require_signed: true` or `SPK_REQUIRE_SIGNED=1`
is set. `file://` repos are exempt, since a directory on your own machine is
yours. A configured key that cannot be read is an error, never "unsigned".
Legacy `.tar.xz` bundles carry no hash pin and are not accepted from signed repos.

`spk repo-status` shows each repo's policy and whether its index verifies right
now (exit 1 if a keyed repo is rejected).

`system-upgrade` considers the installed package database and available
versions rather than a hardcoded category list. PackageKit still exposes its
existing protocol. Repositories that don't publish per-package `sha256` fields
need updated metadata before v2.6.0 can install from them.

`base-system` was rebuilt from source against musl+Clang after the
original copy turned out to be corrupted in the `spk-repo-gun` git history
itself (its `xz` stream ended prematurely). See
[Smech-Labs/SmechDeploy](https://github.com/Smech-Labs/SmechDeploy)'s
`bin/10_bootstrap_musl.sh`, `bin/11_bootstrap_userland_musl.sh`, and
`bin/12_write_etc_skeleton.py` for the actual build process -- every
binary in the rebuilt package was individually verified to execute
correctly (not just compile), with every optional host-only library
dependency (SELinux, OpenSSL, GMP, libcap, ACLs, PCRE, zlib/bzlib/
zstdlib/libseccomp) explicitly disabled at configure time.

## Architecture history

`spk` originally shelled out to `emerge` (Gentoo Portage) and `flatpak`
for `system-install`/`userland-install`/`entire-system-upgrade`, and fetched
package metadata from a GerritHub-hosted repo
([spk-repo-gun](https://review.gerrithub.io/admin/repos/Smech-Labs/spk-repo-gun))
via its REST file-content API. Both of these were removed:

- **No Gentoo/Portage, no Flatpak**: SmechOS is an independent distribution
  with its own build system, not a Gentoo derivative -- `spk` shelling out
  to `emerge` was a leftover from an earlier direction that no longer
  matches how SmechOS is actually built (see
  [Smech-Labs/SmechDeploy](https://github.com/Smech-Labs/SmechDeploy)'s
  `bin/MUSL_BOOTSTRAP_PLAN.md` for the from-source musl+Clang userland
  bootstrap that replaced the old host-copy approach).
- **No GerritHub REST API for package downloads**: GerritHub's
  `/files/{path}/content` endpoint works fine for small files but silently
  *truncates* large binary downloads -- confirmed directly: `base-system.tar.xz`
  fetched through the REST API came back incomplete every time, while the
  exact same file fetched via a plain `git clone` of the repo was the
  correct size (just separately corrupted at the source, an unrelated
  problem). The REST API is built for reviewing source diffs, not serving
  large binaries reliably. GitHub Releases has no such limit.

## Testing

Run `cargo test --locked`. Run the CLI transaction suite with Python 3 and
bubblewrap on Linux (the test process sees itself as root inside the user
namespace and uses temporary target roots, caches, and fixture repositories):

```sh
cargo build --locked
bwrap --unshare-user --uid 0 --gid 0 --dev-bind / / --proc /proc -- \
  python3 tests/transactions.py target/debug/spk
```

## License

MIT, see [LICENSE](LICENSE). Contributions require a DCO sign-off --
see [CONTRIBUTING.md](CONTRIBUTING.md).
