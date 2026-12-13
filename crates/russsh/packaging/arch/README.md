# Arch Linux packages

One `PKGBUILD` supports native builds on **x86_64 Arch Linux** and
**aarch64 Arch Linux ARM**. Each build produces a package for the machine's
architecture, including the binary, desktop launcher, icon, README and licenses.

## Build from a checkout

Install the packaging tools and Rust 1.95 or newer on the build machine:

```sh
sudo pacman -S --needed base-devel rust python
python3 packaging/arch/prepare.py
cd dist/arch
makepkg -s
```

The helper snapshots the current source files (including uncommitted changes),
keeps `pkgver` in sync with `Cargo.toml`, and writes a source checksum, `.SRCINFO`
and `russsh-<version>-<release>.src.tar.gz` in `dist/arch/`. Source archives use
stable ordering, permissions and timestamps; set `SOURCE_DATE_EPOCH` if desired.
Generated files are ignored by Git. Python 3.11+ is needed only to create the
snapshot; recipients of the source package need only the normal build tools.

`makepkg` downloads the locked Cargo dependencies in `prepare()`, then builds
and runs the tests offline. It resolves required Arch dependencies with `-s`.
The release profile strips the binary, and packaging disables C/C++ LTO to avoid
conflicting with Rust's LTO and bundled cryptography code.

Expected binary packages:

| Build machine | Output |
| --- | --- |
| x86_64 Arch Linux | `russsh-0.1.0-1-x86_64.pkg.tar.zst` |
| aarch64 Arch Linux ARM | `russsh-0.1.0-1-aarch64.pkg.tar.zst` |

Install the matching package:

```sh
sudo pacman -U ./russsh-0.1.0-1-$(uname -m).pkg.tar.zst
```

RusSSH also needs a working Vulkan driver for the GPU. A Secret Service provider
stores passwords, an XDG desktop portal backend supplies the import file picker,
and DejaVu Sans Mono is the default terminal font.

## Build on another machine

Copy `dist/arch/russsh-0.1.0-1.src.tar.gz` to either supported architecture:

```sh
tar -xf russsh-0.1.0-1.src.tar.gz
cd russsh
makepkg -s
```

The source package contains everything from this project required to build;
Cargo dependencies are fetched over the network before compilation. No Git
checkout or unpublished repository URL is required. This is suitable for manual
distribution; publishing to the AUR would additionally need a public source URL.

`makepkg` builds for the native architecture. Adding `--ignorearch` on an x86_64
host does not create an ARM binary. Cross builds additionally require an ARM
compiler/linker, the Rust target, an Arch Linux ARM sysroot, a matching makepkg
configuration and a test runner such as QEMU. Prefer building on ARM hardware.

The packaging follows the [Arch Rust package guidelines](https://wiki.archlinux.org/title/Rust_package_guidelines)
and [PKGBUILD manual](https://man.archlinux.org/man/PKGBUILD.5).
