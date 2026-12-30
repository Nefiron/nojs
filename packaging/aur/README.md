# Publishing to the AUR

1. Push the repository and a `v0.1.0` tag to GitHub.
2. Here, run `updpkgsums` (from `pacman-contrib`) to fill in the checksum.
3. Test with `makepkg -s`, then run `makepkg --printsrcinfo > .SRCINFO`.
4. Push `PKGBUILD` and `.SRCINFO` to `ssh://aur@aur.archlinux.org/nojs.git`.

For a new version, raise `version` in `Cargo.toml` and `pkgver` here, then repeat.
