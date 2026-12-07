/* Smoke fixture: make the evdev nodes a Bluetooth remote and a USB pad
 * would expose, and a keyboard with a battery (a HID device, through uhid).
 * Run inside the QEMU guest with access to /dev/uinput and /dev/uhid. */
#include <fcntl.h>
#include <linux/uhid.h>
#include <linux/uinput.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int fail(const char *what)
{
    perror(what);
    return 1;
}

static int emit(int fd, unsigned short type, unsigned short code, int value)
{
    const struct input_event event = { .type = type, .code = code, .value = value };
    const struct input_event syn = { .type = EV_SYN, .code = SYN_REPORT };
    return write(fd, &event, sizeof(event)) == sizeof(event)
        && write(fd, &syn, sizeof(syn)) == sizeof(syn);
}

static int press(int fd, unsigned short type, unsigned short code, int value)
{
    if (!emit(fd, type, code, value))
        return 0;
    usleep(60000);
    return emit(fd, type, code, 0);
}

/* A keyboard (report 1) that says its battery strength (report 2). */
static const unsigned char battery_keyboard[] = {
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01, /* Keyboard */
    0x05, 0x07, 0x19, 0x04, 0x29, 0x2c, 0x15, 0x00, 0x25, 0x01, /* A to Space */
    0x75, 0x01, 0x95, 0x29, 0x81, 0x02,
    0x75, 0x07, 0x95, 0x01, 0x81, 0x03,
    0x85, 0x02, 0x05, 0x06, 0x09, 0x20, /* Battery Strength, 0 to 100 */
    0x15, 0x00, 0x25, 0x64, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02,
    0xc0,
};

/* `fixed`: stay at that level until killed; below 0: run down, then leave. */
static int battery(int fixed)
{
    /* Low is said once, whatever it does around 20%. */
    static const unsigned char levels[] = { 50, 18, 21, 17, 5 };
    const int fd = open("/dev/uhid", O_RDWR | O_NONBLOCK);
    if (fd < 0)
        return fail("/dev/uhid");
    struct uhid_event ev = { .type = UHID_CREATE2 };
    strcpy((char *)ev.u.create2.name, "Smoke battery keyboard");
    strcpy((char *)ev.u.create2.uniq, "smoke-1");
    ev.u.create2.bus = BUS_USB;
    ev.u.create2.rd_size = sizeof(battery_keyboard);
    memcpy(ev.u.create2.rd_data, battery_keyboard, sizeof(battery_keyboard));
    if (write(fd, &ev, sizeof(ev)) < 0)
        return fail("create the keyboard");
    for (unsigned i = 0; fixed >= 0 || i < sizeof(levels); i++) {
        /* Answer the questions for a report: none to give, it will come. */
        for (int t = 0; t < 30; t++) {
            while (read(fd, &ev, sizeof(ev)) > 0) {
                if (ev.type != UHID_GET_REPORT)
                    continue;
                const unsigned id = ev.u.get_report.id;
                memset(&ev, 0, sizeof(ev));
                ev.type = UHID_GET_REPORT_REPLY;
                ev.u.get_report_reply.id = id;
                ev.u.get_report_reply.err = 5; /* EIO */
                if (write(fd, &ev, sizeof(ev)) < 0)
                    return fail("answer");
            }
            usleep(100000);
        }
        memset(&ev, 0, sizeof(ev));
        ev.type = UHID_INPUT2;
        ev.u.input2.size = 2;
        ev.u.input2.data[0] = 2;
        ev.u.input2.data[1] = fixed >= 0 ? fixed : levels[i];
        if (write(fd, &ev, sizeof(ev)) < 0)
            return fail("send the level");
    }
    sleep(4); /* the toast, for the screenshot */
    return 0; /* closing uhid removes the keyboard */
}

int main(int argc, char **argv)
{
    if ((argc == 2 || argc == 3) && !strcmp(argv[1], "battery"))
        return battery(argc == 3 ? atoi(argv[2]) : -1);
    if (argc != 2 || (strcmp(argv[1], "remote") && strcmp(argv[1], "gamepad")))
        return 2;
    const int gamepad = !strcmp(argv[1], "gamepad");
    const unsigned short ok = gamepad ? BTN_SOUTH : KEY_OK;
    const int fd = open("/dev/uinput", O_WRONLY);
    if (fd < 0)
        return fail("/dev/uinput");

    struct uinput_setup setup = { .id.bustype = gamepad ? BUS_USB : BUS_BLUETOOTH };
    strcpy(setup.name, gamepad ? "Smoke gamepad" : "Smoke Bluetooth remote");
    if (ioctl(fd, UI_SET_EVBIT, EV_KEY) < 0 || ioctl(fd, UI_SET_KEYBIT, ok) < 0)
        return fail("set key capability");
    if (gamepad) {
        struct uinput_abs_setup hat = {
            .code = ABS_HAT0Y,
            .absinfo = { .minimum = -1, .maximum = 1 },
        };
        if (ioctl(fd, UI_SET_EVBIT, EV_ABS) < 0 || ioctl(fd, UI_ABS_SETUP, &hat) < 0)
            return fail("set hat capability");
    } else if (ioctl(fd, UI_SET_KEYBIT, KEY_UP) < 0) {
        return fail("set Up capability");
    }
    if (ioctl(fd, UI_DEV_SETUP, &setup) < 0 || ioctl(fd, UI_DEV_CREATE) < 0)
        return fail("create evdev node");

    sleep(1); /* let the shell open the newly registered node */
    if (gamepad) {
        if (!press(fd, EV_ABS, ABS_HAT0Y, 1))
            return fail("press hat down");
        usleep(450000); /* let the choice screen update its focus */
    }
    if (!press(fd, EV_KEY, ok, 1))
        return fail("press OK");
    usleep(450000);
    return ioctl(fd, UI_DEV_DESTROY) < 0 ? fail("remove evdev node") : 0;
}
