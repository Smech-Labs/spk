# Changelog

## 2.7.1 (in progress)

Release criterion (Smech): Plasma Discover recognizes spk, picks it as a backend and installs Firefox.

Done so far:
- Listing, search and info no longer load the file lists, which only dependency solving needs.
- The confirmation asks `[Y/N/S]` (yes, no, simulate); simulating lists every action, has rpm test it and changes nothing.
- Every action is reported while it happens: phases, packages, scriptlets, triggers and key imports.
- A progress bar of spk's own for downloading, installing and removing packages, shown on terminals only.
- A metalink server that lags behind the mirrors no longer breaks updates: cached, already verified metadata is kept
  when a mirror serves exactly it and the metalink only knows older files. Found by the Discover install test.
- A checksum that cannot be computed is reported as that, not as a mirror mismatch.
- A running smech-linux kernel is protected like any other kernel.
- Repository files are read from all the directories DNF uses, including `/usr/share/dnf5/repos.d` (where Fedora
  Rawhide now ships them) and the override directories; `spk repo enable|disable` writes an override for a packaged
  file instead of editing it. Found by the release test: spk saw no repositories on a current Fedora.
- `spk distro-sync [pkg...]` makes packages match the repositories exactly, downgrading where they offer an older
  version (dnf distro-sync). `spk downgrade <pkg>...` moves to the next older version.
- `spk install name-version` and `name-version-release` select a version; an older one is installed as a downgrade.
- Tested: several packages in one `install`, one unknown name failing the whole command, upgrade not downgrading.

- `--json` output for front ends (queries print arrays, transactions print JSON lines); `list updates`.
- `spk update` installs the repository's AppStream catalog (repomd data types `appstream` and `appstream-icons`) into
  `/var/cache/swcatalog`, so software centers can list applications.
- RPM-style version comparison; JSON listings show the newest version of each package.
- **Naming (JSON change):** SmechOS writes RPM's Epoch:Version-Release as RPMEVR, because EVR means Evert in SmechOS. In `--json`
  output the key `evr` is now `rpmevr`, in packages and in plan steps. The code follows (`rpmevr_cmp`, the `rpmevr` fields).
  libsolv's own `solvable:evr` key is not ours and keeps its name. Front ends that read `evr` (the Discover backend) must read `rpmevr`.

- `--only-repo=<id>` solves against one repository alone (disables the others for the run). Used for a snapshot pivot or an
  Evert: `spk distro-sync --only-repo=<snapshot>` cannot be outvoted by a higher build in another repository.
- `--allowerasing` lets the solver remove installed packages to resolve a conflict (spk's protected packages are still refused).
- `evert` marker: a repository can publish repomd data type `evert` listing withdrawn builds. spk hides them, replaces
  installed ones with the best remaining build, and runs `upgrade` as a distro-sync while the marker is present.
- With `--only-repo`, spk warns when another enabled repository still offers a higher-epoch build.
- Install-only packages (kernels): new versions are added, not swapped in; `installonly_limit` (default 3) is kept
  and the running kernel is never removed.
- `metalink` and `mirrorlist` repositories, and several `baseurl` entries, with fallback between mirrors.
- `$releasever` as DNF finds it (`--releasever`, `/etc/dnf/vars`, `system-release(releasever)`), also in `gpgkey`.
- A freshly built root with an empty `/var/lib/rpm` is read correctly, and a database spk cannot read is an error
  instead of an empty system.
- No distribution-specific names in spk: protected packages come from a small built-in list, the `system-release`
  provider and `protected.d` files (spk's and DNF's).

To do: the Plasma Discover backend is in `github.com/Smech-Labs/smechos-discover-spk` and passes its tests; the install
test in a real session (Discover installs Firefox) is what is left.

## 2.7.0.2

spk is universal: no channels, no built-in repositories.

- The `spk channel` command is gone, and so are the built-in `rolling` and `rolling-testing` definitions. spk uses
  whatever the `.repo` files describe, so any repository layout works, SmechOS's or not. SmechOS ships `smechos.repo`
  like any distribution ships its repository files; moving between its repositories is `spk repo enable|disable`.
- New options like dnf's: `--enablerepo=<id>` and `--disablerepo=<id>` (`*` for all, comma-separated) change the
  enabled repositories for one run.
- With no `.repo` files spk says that no repository is enabled instead of assuming SmechOS.
- Cargo wants three-part versions, so 2.7.0.2 is `2.7.0+2` in Cargo.toml and is shown as 2.7.0.2.

## 2.7.0.1

Repository configuration is now universal.

- Repositories are standard `.repo` files (every `*.repo` in `/etc/yum.repos.d/`, `SPK_REPO_DIR` overrides), the
  format dnf and yum use, so any vendor repository works as it is. The spk-specific `/etc/spk-repo-conf.yaml`
  and `SPK_REPO_CONF` are gone, and so is the YAML dependency.
- The channel is which of `rolling` and `rolling-testing` is enabled; `spk channel` and `spk repo enable|disable`
  edit `enabled=` in the file that defines the repository and leave the rest of the file alone.
- Without any `.repo` file the two SmechOS repositories are built in.
- `$releasever` is expanded (VERSION_ID of the system, or `rolling`). Repositories that only have a `metalink` or
  `mirrorlist` are refused with a clear message.
- Cargo wants three-part versions, so 2.7.0.1 is `2.7.0+1` in Cargo.toml and is shown as 2.7.0.1.

## 2.7.0

spk now manages RPM packages. This is a breaking change: the `.spkg` format,
the Ed25519-signed index and the old config format are gone. RC4 systems stay
on the 2.6 line (security fixes only).

- Packages and repositories are standard RPM: `repomd.xml`, `primary.xml`,
  `filelists.xml`. Dependency solving is libsolv in its RPM mode (rich
  dependencies, obsoletes, weak dependencies), so spk and `rpm` agree.
- Installation and removal run through `rpm` in one transaction, so
  scriptlets, triggers and file handling are rpm's. `SPK_ROOT` installs into
  another root.
- Trust: repository metadata is checked against `repomd.xml.asc` with the
  repository key, every download against the checksum in the metadata, and
  every package signature by rpm itself. Unsigned packages are refused.
- Channels: `rolling` (default) and `rolling-testing`, each a separate
  repository. Two repositories exist by default (there are no nonfree repositories); only those of the followed channel are active.
  `spk channel [name]`, `spk repo list|enable|disable`.
- Commands: install, remove, upgrade, search, info, list, update, clean.
  Options -y, -n/--dry-run, -C/--cached.
- Parallel, resumable package downloads with a cache.
- Protected packages (spk, rpm, glibc, bash, systemd, coreutils, filesystem,
  smechos-release) cannot be removed.
- New: `tests/e2e.sh`, an end-to-end test against a signed local repository.
- Not yet: the Discover backend (2.7.1), offline updates, rollback.


## 2.6.2

- Add an optional `directory` to repository entries. Indexes, signatures,
  and downloads use the selected subdirectory. Existing flat repos are unchanged.

## 2.6.1

- Report an unreachable repository as an error that names the cause (for
  example a missing CA bundle, curl error 77) instead of silently skipping it
  and answering `Unknown packages` for packages the repository publishes.
- Create the private transaction staging directory in-process instead of
  running `mktemp`, which the base image may not ship. This fixes
  `No such file or directory (os error 2)` after the downloads finished.

## 2.6.0

- Plan multi-package install, remove, and system upgrades together. Ask for
  confirmation unless `--yes` is supplied; accept Enter as No.
- Cache parallel, resumable downloads and verify all archive checksums before
  installing. Report progress without terminal control codes when redirected.
- Use libsolv exclusively for dependency resolution.
- Retire package build, image build, and deploy commands. Move project
  information into `spk version`.
- Use the name Smech Package Keeper consistently.
