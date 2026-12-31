# Built by tools/package.sh from an already staged tree (no compilation here).
# Defines passed in: jantar_version, staging.
%global debug_package %{nil}
%global _build_id_links none
# Binaries are already stripped by cargo.
%global __strip /bin/true

Name:           jantar
Version:        %{jantar_version}
Release:        1
Summary:        Lightweight graphical shell for Wayland (on labwc)
License:        GPL-3.0-or-later
URL:            https://github.com/spidero/jantar
Packager:       Piotr Skwarna <piotr@skwarna.eu>
Requires:       jantar-amber = %{version}-%{release}
Requires:       labwc
# The plugin catalog: downloads and its signature (jantar-shell plugin, settings).
Requires:       curl
Requires:       gnupg2
Recommends:     xdg-utils
Recommends:     grim
Recommends:     wl-clipboard
Recommends:     udisks2
Recommends:     polkit
Recommends:     breeze-cursor-theme
# Adwaita-dark: GTK 3 programs with a dark Jantar.
Recommends:     gnome-themes-extra
Recommends:     xdg-desktop-portal-wlr
Recommends:     xdg-desktop-portal-gtk
# A polkit agent asks for the administrator password; any of these (jantar-shell autostart).
Recommends:     (mate-polkit or lxqt-policykit or polkit-kde)
Recommends:     jantar-wallpapers-amber
# Printing, and the program the settings open for it (Settings > Printers says how).
Suggests:       cups
Suggests:       system-config-printer
# The login screen (jantar-greeter).
Suggests:       greetd
Suggests:       jantar-wallpapers-all
Suggests:       jantar-wallpapers-resin
Suggests:       jantar-wallpapers-mountains
Suggests:       jantar-wallpapers-baltic
Suggests:       jantar-wallpapers-minimal
Suggests:       jantar-wallpapers-atlas
Suggests:       jantar-wallpapers-antiqua
Suggests:       jantar-wallpapers-caelum
Suggests:       jantar-wallpapers-montes
Suggests:       jantar-wallpapers-urbes
Suggests:       orca
Suggests:       speech-dispatcher
Suggests:       wvkbd

%description
Jantar is a lightweight graphical shell for Wayland written in Rust: wallpaper, panel,
desktop icons and a settings application, running on the labwc compositor. Choose the
"Jantar" session on the login screen.

%package -n jantar-amber
Summary:        Two-panel file manager of the Jantar shell
Recommends:     xdg-utils
Recommends:     openssh-clients
Recommends:     fuse-sshfs
Recommends:     gvfs-fuse
Recommends:     gvfs-smb

%description -n jantar-amber
Amber is a simple two-panel file manager driven by the keyboard (F5 copy, F6 move,
F7 new folder, F8 to the Trash), part of the Jantar shell. In the Jantar session it opens
folders and the Trash.

%package -n jantar-remote
Summary:        Remote desktop plugin of the Jantar shell (VNC)
Requires:       jantar = %{version}-%{release}
Requires:       wayvnc >= 0.9
Requires:       util-linux
Requires:       systemd
# ssh-keygen: the key for a network address (jantar-remote setup).
Recommends:     openssh

%description -n jantar-remote
A widget that shows this screen to a VNC viewer through wayvnc, only while the user wants
it: two clicks turn it on, one turns it off. It is reached through SSH; listening on the
network needs a password and encryption. Installing it turns nothing on, and no other
Jantar package installs it.

%install
cp -a %{staging}/. %{buildroot}/

%files
%license /usr/share/licenses/jantar/LICENSE
/usr/bin/jantar-shell
/usr/bin/jantar-settings
/usr/bin/jantar-term
/usr/bin/jantar-lock
%config(noreplace) /etc/pam.d/jantar-lock
/usr/bin/jantar-session
/usr/bin/jantar-kiosk
/usr/bin/jantar-greeter
/usr/share/applications/jantar-settings.desktop
/usr/share/applications/jantar-term.desktop
/usr/share/icons/hicolor/scalable/apps/jantar.svg
/usr/share/icons/hicolor/scalable/apps/jantar-term.svg
/usr/share/jantar/
# In a package of its own.
%exclude /usr/share/jantar/plugins/remote
/usr/share/wayland-sessions/jantar.desktop
/usr/share/wayland-sessions/kiosk-jantar.desktop
/usr/share/sddm/themes/jantar/
/usr/share/xdg-desktop-portal/jantar-portals.conf
/usr/share/polkit-1/actions/eu.skwarna.jantar.time-server.policy

%files -n jantar-amber
%license /usr/share/licenses/jantar-amber/LICENSE
/usr/bin/jantar-amber
/usr/share/applications/jantar-amber.desktop
/usr/share/icons/hicolor/scalable/apps/jantar-amber.svg
/usr/share/applications/jantar-mimeapps.list

%files -n jantar-remote
%license /usr/share/licenses/jantar-remote/LICENSE
/usr/bin/jantar-remote
/usr/share/jantar/plugins/remote/
