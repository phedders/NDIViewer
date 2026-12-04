# Versioning and packaging

## Version source of truth

The project version lives in [`VERSION.txt`](../VERSION.txt) as plain `X.Y.Z`.
Packaging metadata is checked against it:

```sh
make check-version
```

After editing `VERSION.txt`, synchronise the other files with:

```sh
make sync-version
```

## Rebuild version policy

Every rebuild that produces distributable artifacts increments the **minor**
version and resets the patch version: `0.1.0 -> 0.2.0`, `0.2.3 -> 0.3.0`.
Use the combined target, which bumps once and then rebuilds Debian, RPM/SRPM,
and Android release APKs:

```sh
make rebuild
```

Use `make bump-minor` only when you want to bump without rebuilding.

That updates:

- `Cargo.toml` (`[package] version`)
- `Cargo.lock` (local package version)
- `debian/changelog` (top entry, or a new entry when using `dch`)
- `packaging/rpm/ndi-viewer.spec` (`Version:`)

`make check-version` is also run automatically by all packaging targets.

## Debian package

Build a binary package:

```sh
make deb
```

This runs `dpkg-buildpackage -b -us -uc` and writes the `.deb` (plus
`.buildinfo`/`.changes`) next to the project directory. It uses the normal
Debian tooling and needs:

```
debhelper, cargo, rustc, pkg-config,
libasound2-dev, libwayland-dev, libxkbcommon-dev, libx11-dev, libxcb1-dev
```

The package installs:

- `/usr/bin/ndi-viewer`
- `/usr/share/applications/ndi-viewer.desktop`
- `/usr/share/icons/hicolor/scalable/apps/ndi-viewer.svg`
- `/usr/share/man/man1/ndi-viewer.1.gz`
- `/usr/share/doc/ndi-viewer/` (README, changelog, copyright, README.Debian)

`debian/rules` calls Cargo directly, so it works without `dh-cargo`. A clean
build downloads crates according to `Cargo.lock`. For an offline Debian build,
vendor the crates first with `cargo vendor` and add a `.cargo/config.toml`
pointing at the vendor directory.

The maintainer address (`maintainers@example.com`), Debian `Homepage` and RPM
`URL` are placeholders; update them before distributing packages.

The proprietary NDI runtime is **not** packaged; see `debian/README.Debian`.
The Android SDK and APK build outputs are also excluded from Debian/RPM source
tarballs; build the Android app separately with `android/build-apk.sh`.

## RPM and SRPM

Build an SRPM:

```sh
make srpm
```

Output: `build/rpmbuild/SRPMS/ndi-viewer-<version>-1.src.rpm`, alongside a
source tarball in `build/ndi-viewer-<version>.tar.gz`.

Build a binary RPM from that SRPM:

```sh
make rpm
# or: RPM_CHECK_DEPS=1 make rpm   on a real RPM build host
```

Output: `build/rpmbuild/RPMS/<arch>/ndi-viewer-<version>-1.<arch>.rpm`.

The spec installs the same binary, desktop file, icon and man page as the
Debian package, plus `%doc README.md` and `%license LICENSE`.

Notes:

- On Debian/Ubuntu, `rpmbuild` cannot resolve the Fedora-style
  `BuildRequires` (`cargo`, `rust`, `pkgconfig(...)`) from the local RPM
  database, so `make rpm` uses `--nodeps`. The build still needs those tools
  installed on the host.
- For Fedora/EL builds, run on an RPM host (or in `mock`) with
  `RPM_CHECK_DEPS=1`; the Rust crates must be available from crates.io or
  vendored for offline builds.
- `%{?dist}` is appended by the target distribution, as usual.
- Build RPMs on the target distribution (or in `mock`) for correct glibc and
  library versions. A binary RPM built on Debian is useful for testing but
  inherits Debian's glibc symbol versions.

## Runtime requirement

Neither package contains the NDI runtime. Users must install the NDI 6 runtime
(recommended; native NDI|HX2/HX3 decoding) or an NDI 5 runtime separately.
`ndi-viewer --info` shows the detected runtime and capabilities.
