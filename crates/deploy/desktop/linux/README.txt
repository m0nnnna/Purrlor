Purrlor for Linux systems without .deb packages.

Run ./purrlor. It needs WebKitGTK 4.1, libsoup 3, libxdo, and GStreamer with its base, good, libav and
PulseAudio plugins (libav is what plays MP4 videos). For sharing a screen it also wants PipeWire and your
desktop's portal.

This copy says when a new version is out, but doesn't install it: download it from the release page.
For a menu entry, copy purrlor.desktop to ~/.local/share/applications and set its Exec lines to where
the program is, and purrlor.png to ~/.local/share/icons.
