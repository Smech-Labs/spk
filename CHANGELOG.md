# Changelog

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
