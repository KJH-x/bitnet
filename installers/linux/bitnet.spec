%global debug_package %{nil}
%global _build_id_links none
# The Cargo release ELF files have already been stripped and attested.
%global __brp_strip %{nil}
%global __brp_strip_comment_note %{nil}
%global __brp_strip_static_archive %{nil}
Name: bitnet
Version: %{bitnet_version}
Release: 1%{?dist}
Summary: BitNet Campus Network Desktop Client and Personal Engine
License: MIT
URL: https://github.com/KJH-x/bitnet
Source0: %{bitnet_source}
Source1: bitnet.desktop
Source2: bitnet.svg
Requires: glibc >= %{bitnet_glibc}
Requires: libX11, libxkbcommon, fontconfig, libwayland-client
Recommends: libsecret
Conflicts: bitnet-core, bitnet-gui

%description
BitNet connects to the BIT campus network using a separate personal engine,
with a desktop client and a command-line interface.
The package includes a terminal interface and an on-demand web log viewer.

%prep
%setup -q

%install
install -d "%{buildroot}%{_bindir}" "%{buildroot}%{_datadir}/applications" \
    "%{buildroot}%{_datadir}/icons/hicolor/scalable/apps" "%{buildroot}%{_docdir}/bitnet"
for program in bitnet-engine bitnet-cli bitnet-maint bitnet-gui bitnet-tray bitnet-tui bitnet-web; do
    install -m 0755 "$program" "%{buildroot}%{_bindir}/$program"
done
install -m 0644 "%{SOURCE1}" "%{buildroot}%{_datadir}/applications/bitnet.desktop"
install -m 0644 "%{SOURCE2}" "%{buildroot}%{_datadir}/icons/hicolor/scalable/apps/bitnet.svg"
install -m 0644 licenses/* "%{buildroot}%{_docdir}/bitnet"

%files
%license LICENSE
%doc %{_docdir}/bitnet/
%{_bindir}/bitnet-engine
%{_bindir}/bitnet-cli
%{_bindir}/bitnet-maint
%{_bindir}/bitnet-gui
%{_bindir}/bitnet-tray
%{_bindir}/bitnet-tui
%{_bindir}/bitnet-web
%{_datadir}/applications/bitnet.desktop
%{_datadir}/icons/hicolor/scalable/apps/bitnet.svg
