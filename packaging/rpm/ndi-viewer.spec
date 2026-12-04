Name:           ndi-viewer
Version:        0.2.0
Release:        1%{?dist}
Summary:        Low-latency NDI viewer for Wayland and X11
License:        MIT
URL:            https://github.com/ndi-viewer/ndi-viewer
Source0:        %{name}-%{version}.tar.gz

# The viewer is a small standalone binary; do not generate a separate
# debuginfo package. This also keeps builds working on hosts without eu-strip.
%global debug_package %{nil}

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  pkgconfig(alsa)
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(xkbcommon)
BuildRequires:  pkgconfig(x11)
BuildRequires:  pkgconfig(xcb)
Requires:       hicolor-icon-theme

%description
ndi-viewer is a native NDI client for Wayland and X11. It loads an installed
NDI 5 or NDI 6 runtime dynamically and displays full NDI, NDI|HX2 and NDI|HX3
streams, including alpha and 10-bit formats.

The viewer uses a software surface, so no GPU or Vulkan support is required.
NDI audio is played through the default output device with a short jitter
buffer.

The proprietary NDI runtime is not included in this package. Install the NDI 6
runtime (recommended) or NDI 5 runtime from Vizrt/NDI before using the viewer.

%prep
%autosetup

%build
cargo build --release --locked

%check
cargo test --release --locked

%install
install -Dm755 target/release/ndi-viewer %{buildroot}%{_bindir}/ndi-viewer
install -Dm644 packaging/ndi-viewer.desktop %{buildroot}%{_datadir}/applications/ndi-viewer.desktop
install -Dm644 packaging/ndi-viewer.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/ndi-viewer.svg
install -Dm644 packaging/ndi-viewer.1 %{buildroot}%{_mandir}/man1/ndi-viewer.1

%files
%{_bindir}/ndi-viewer
%{_datadir}/applications/ndi-viewer.desktop
%{_datadir}/icons/hicolor/scalable/apps/ndi-viewer.svg
%{_mandir}/man1/ndi-viewer.1*
%doc README.md
%license LICENSE

%changelog
* Sun Nov 15 2026 ndi-viewer maintainers <maintainers@example.com> - 0.2.0-1
- HUD hidden by default; add --hud and H/? toggles.
- Source menu, active LAN scan, resolution menu, and low-bandwidth fallback.
- Android graphical menus and Android TV APK; release builds.

* Fri Nov 13 2026 ndi-viewer maintainers <maintainers@example.com> - 0.1.0-1
- Initial package.
- Native Wayland/X11 NDI viewer with NDI 5/6 runtime loading.
- Full NDI, NDI|HX2 and NDI|HX3, alpha and 10-bit formats.
