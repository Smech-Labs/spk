# Changelog

## 2.6.0

- Plan multi-package install, remove, and system upgrades together. Ask for
  confirmation unless `--yes` is supplied; accept Enter as No.
- Cache parallel, resumable downloads and verify all archive checksums before
  installing. Report progress without terminal control codes when redirected.
- Use libsolv exclusively for dependency resolution.
- Retire package build, image build, and deploy commands. Move project
  information into `spk version`.
- Use the name Smech Package Keeper consistently.
