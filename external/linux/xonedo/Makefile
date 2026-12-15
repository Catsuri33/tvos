# SPDX-License-Identifier: GPL-2.0-or-later
# xonedo's Kbuild, built in. The bus comes first: built-in drivers start in
# link order, and the dongle and the gamepad driver need the bus registered.
obj-$(CONFIG_JOYSTICK_XONE) += xone_gip.o xone_dongle.o xone_gip_gamepad.o

xone_gip-y := bus/bus.o bus/protocol.o auth/auth.o auth/crypto.o driver/common.o
xone_dongle-y := transport/dongle.o transport/mt76.o
xone_gip_gamepad-y := driver/gamepad.o
