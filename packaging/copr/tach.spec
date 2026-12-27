# COPR spec for tach (https://copr.fedorainfracloud.org/coprs/kentobias/tach/).
#
# Rendered by scripts/render_packaging.py from packaging/copr/tach.spec when .copr/Makefile
# builds the SRPM: the version and changelog entry come from Cargo.toml in the cloned checkout,
# so nothing in the repository records a release.
#
# Source0 is a LOCAL tarball built by .copr/Makefile from that checkout, not a tag URL, so a PR
# can build its own SRPM and the package is the code COPR actually cloned.
#
# Written for COPR with "Enable internet access during builds" ON, so `cargo build` resolves
# crates.io at build time with no vendor tarball. Keep --locked on every cargo invocation.

%{!?bash_completions_dir:%global bash_completions_dir %{_datadir}/bash-completion/completions}
%{!?zsh_completions_dir:%global zsh_completions_dir %{_datadir}/zsh/site-functions}
%{!?fish_completions_dir:%global fish_completions_dir %{_datadir}/fish/vendor_completions.d}
%{!?nushell_completions_dir:%global nushell_completions_dir %{_datadir}/nushell/vendor/autoload}
%{!?build_rustflags:%global build_rustflags -Copt-level=3 -Cdebuginfo=2 -Ccodegen-units=1 -Cstrip=none -Cforce-frame-pointers=yes}

Name:           tach
Version:        @VERSION@
Release:        1%{?dist}
Summary:        Pure-Rust terminal system monitor with braille wave graphs and glow bars

License:        GPL-3.0-or-later
URL:            https://github.com/l1a/tach
Source0:        %{name}-%{version}.tar.gz

ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
Requires:       hicolor-icon-theme

%description
tach is a pure-Rust terminal system monitor combining btop-class system depth
with smooth-scrolling 2x4 braille area waves, mirrored dual-horizon disk and
network I/O charts, animated 3/8-height slim glow bars, and borderless chrome.
It uses retch-sysinfo for live telemetry across CPU, memory, GPU/NPU, storage,
network, sensors, battery, and PID-reuse-safe process signaling.

%prep
%autosetup -n %{name}-%{version}

%build
export CARGO_HOME=%{_builddir}/cargo-home
# Fedora's rustc flags include -Cdebuginfo=2 -Cstrip=none so rpm can extract
# debuginfo subpackages cleanly while still compiling with -Copt-level=3.
export RUSTFLAGS="%{build_rustflags}"

cargo build --release --locked

%install
# Not stripped here: rpm extracts symbols into debuginfo before stripping.
install -Dpm0755 target/release/tach %{buildroot}%{_bindir}/tach
install -Dpm0644 man/tach.1 %{buildroot}%{_mandir}/man1/tach.1
install -Dpm0644 README.md %{buildroot}%{_pkgdocdir}/README.md
install -Dpm0644 assets/tach.desktop %{buildroot}%{_datadir}/applications/tach.desktop
install -Dpm0644 assets/tach.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/tach.svg
install -Dpm0644 assets/tach.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/tach.png

install -d %{buildroot}%{bash_completions_dir}
install -d %{buildroot}%{zsh_completions_dir}
install -d %{buildroot}%{fish_completions_dir}
install -d %{buildroot}%{nushell_completions_dir}
target/release/tach --completions bash    > %{buildroot}%{bash_completions_dir}/tach
target/release/tach --completions zsh     > %{buildroot}%{zsh_completions_dir}/_tach
target/release/tach --completions fish    > %{buildroot}%{fish_completions_dir}/tach.fish
target/release/tach --completions nushell > %{buildroot}%{nushell_completions_dir}/50tach-completions.nu

%check
export CARGO_HOME=%{_builddir}/cargo-home
cargo test --release --locked

%files
%license LICENSE
%doc %{_pkgdocdir}/README.md
%{_bindir}/tach
# Glob is load-bearing: rpm compresses man pages to tach.1.gz on install.
%{_mandir}/man1/tach.1*
%{bash_completions_dir}/tach
%{zsh_completions_dir}/_tach
%{fish_completions_dir}/tach.fish
%dir %{_datadir}/nushell
%dir %{_datadir}/nushell/vendor
%dir %{nushell_completions_dir}
%{nushell_completions_dir}/50tach-completions.nu
%{_datadir}/applications/tach.desktop
%{_datadir}/icons/hicolor/scalable/apps/tach.svg
%{_datadir}/icons/hicolor/256x256/apps/tach.png

%changelog
@CHANGELOG@
