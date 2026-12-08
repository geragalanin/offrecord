# How Offrecord's disk image looks when it opens: a window the size of the
# picture behind it, the app on the left and an Applications shortcut on the
# right, no toolbar or sidebar, and the app's icon on the mounted disk.
# background.swift draws the picture and repeats the size and the two points
# below; change them together.
#
# scripts/release-macos.sh runs dmgbuild with it. dmgbuild writes all of this
# into the image's own Finder settings (.DS_Store) without driving Finder, so
# the image comes out the same on a CI runner as on a Mac:
#
#     dmgbuild -s scripts/dmg/settings.py -D app=<…/Offrecord.app> \
#       -D background=scripts/dmg/background.png -D icon=<icon.icns> \
#       Offrecord <image.dmg>
#
# dmgbuild runs this file with `defines` holding the -D values.

import os.path

application = defines["app"]  # noqa: F821 (provided by dmgbuild)
app_name = os.path.basename(application.rstrip("/"))

# APFS with lzfse: quick to open, and every Mac Offrecord runs on reads it.
filesystem = "APFS"
format = "ULFO"

files = [application]
symlinks = {"Applications": "/Applications"}

# The disk shows the app's icon while it is mounted.
icon = defines["icon"]  # noqa: F821

# The picture; dmgbuild finds background@2x.png beside it and pairs the two.
background = defines["background"]  # noqa: F821

# Finder's stored bounds include the title bar: 32 points on macOS 26 and
# later, 28 before. So the content is 600 x 380 there and 600 x 384 on
# macOS 14 and 15, and the picture is 384 tall.
window_rect = ((200, 640), (600, 380 + 32))
default_view = "icon-view"
icon_size = 128
text_size = 13
icon_locations = {
    app_name: (165, 168),
    "Applications": (435, 168),
}
