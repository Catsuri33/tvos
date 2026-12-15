/* Smoke fixture: make the evdev nodes a Bluetooth remote and a USB pad
 * would expose, a keyboard with a battery, and two controllers their kernel
 * drivers read as real ones (a DualSense, a cheap USB pad), through uhid.
 * Run inside the QEMU guest with access to /dev/uinput and /dev/uhid:
 *   qemu-input remote | gamepad | battery [level]
 *   qemu-input dualsense | usbpad [seconds]   (stays forever without) */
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

/* A DualSense on USB, as hid-playstation expects it: report 1 in (63
 * bytes), report 2 out (47: rumble, lights), features 5 (calibration),
 * 9 (pairing: its address) and 0x20 (firmware). Only the sizes matter to
 * the driver, which reads the reports itself. */
static const unsigned char dualsense_rdesc[] = {
    0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, /* Game Pad */
    0x06, 0x00, 0xff, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08,
    0x85, 0x01, 0x09, 0x20, 0x95, 0x3f, 0x81, 0x02,
    0x85, 0x02, 0x09, 0x21, 0x95, 0x2f, 0x91, 0x02,
    0x85, 0x05, 0x09, 0x22, 0x95, 0x28, 0xb1, 0x02,
    0x85, 0x09, 0x09, 0x23, 0x95, 0x13, 0xb1, 0x02,
    0x85, 0x20, 0x09, 0x24, 0x95, 0x3f, 0xb1, 0x02,
    0xc0,
};

/* A cheap USB pad (DragonRise 0079:0006) as hid-generic reads it: X, Y,
 * Z, Rx and Rz, a hat and 12 numbered buttons. Its layout comes from SDL's
 * database. */
static const unsigned char usbpad_rdesc[] = {
    0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, /* Joystick */
    0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08, 0x95, 0x05,
    0x09, 0x30, 0x09, 0x31, 0x09, 0x32, 0x09, 0x33, 0x09, 0x35, 0x81, 0x02,
    0x09, 0x39, 0x25, 0x07, 0x75, 0x04, 0x95, 0x01, 0x81, 0x42, /* hat */
    0x81, 0x03,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x0c, 0x25, 0x01, 0x75, 0x01, 0x95, 0x0c, 0x81, 0x02,
    0x75, 0x04, 0x95, 0x01, 0x81, 0x03,
    0xc0,
};

static void put16(unsigned char *p, int v)
{
    p[0] = v & 0xff;
    p[1] = (v >> 8) & 0xff;
}

/* A feature report the DualSense's driver asks for, `size` bytes with its
 * id. Calibration: gyro biases, plus and minus for each axis, speed, then
 * accelerometer plus and minus (little-endian). */
static int dualsense_feature(unsigned char rnum, unsigned char *data)
{
    memset(data, 0, 64);
    data[0] = rnum;
    switch (rnum) {
    case 0x05: {
        static const short cal[] = { 0, 0, 0, 8000, -8000, 8000, -8000, 8000, -8000,
                                     540, 540, 8192, -8192, 8192, -8192, 8192, -8192 };
        for (unsigned i = 0; i < sizeof(cal) / sizeof(cal[0]); i++)
            put16(data + 1 + 2 * i, cal[i]);
        return 41;
    }
    case 0x09: /* the address, backwards */
        memcpy(data + 1, "\x01\x00\x5e\xa1\x7e\xa7", 6);
        return 20;
    case 0x20:
        return 64;
    default:
        return -1;
    }
}

struct pad {
    int fd;
    int dualsense;
    unsigned char rumble[2];
};

/* Answer what the driver asks, and say when it rumbles. */
static int pad_serve(struct pad *p)
{
    struct uhid_event ev;
    while (read(p->fd, &ev, sizeof(ev)) > 0) {
        if (ev.type == UHID_OUTPUT && p->dualsense && ev.u.output.size >= 5 && ev.u.output.data[0] == 2
            && (ev.u.output.data[1] & 0x03)) {
            const unsigned char strong = ev.u.output.data[4], weak = ev.u.output.data[3];
            if (strong != p->rumble[0] || weak != p->rumble[1])
                printf("fake pad rumbles: strong %u weak %u\n", strong, weak);
            p->rumble[0] = strong;
            p->rumble[1] = weak;
            fflush(stdout);
        } else if (ev.type == UHID_GET_REPORT) {
            const unsigned id = ev.u.get_report.id;
            unsigned char data[64];
            const int size = p->dualsense ? dualsense_feature(ev.u.get_report.rnum, data) : -1;
            memset(&ev, 0, sizeof(ev));
            ev.type = UHID_GET_REPORT_REPLY;
            ev.u.get_report_reply.id = id;
            if (size < 0) {
                ev.u.get_report_reply.err = 5; /* EIO */
            } else {
                ev.u.get_report_reply.size = size;
                memcpy(ev.u.get_report_reply.data, data, size);
            }
            if (write(p->fd, &ev, sizeof(ev)) < 0)
                return 0;
        }
    }
    return 1;
}

/* Serve the driver for `ms` milliseconds. */
static int pad_wait(struct pad *p, int ms)
{
    for (; ms > 0; ms -= 20) {
        if (!pad_serve(p))
            return 0;
        usleep(20000);
    }
    return 1;
}

/* The DualSense's input report: sticks, triggers, hat and buttons. */
static int dualsense_send(struct pad *p, unsigned char rx, unsigned char ry, unsigned char l2,
                          unsigned char hat, unsigned char face)
{
    static unsigned char seq;
    struct uhid_event ev = { .type = UHID_INPUT2 };
    unsigned char *r = ev.u.input2.data;
    ev.u.input2.size = 64;
    r[0] = 1;
    r[1] = r[2] = 0x80; /* left stick centred */
    r[3] = rx;
    r[4] = ry;
    r[5] = l2;
    r[7] = seq++;
    r[8] = hat | face; /* hat 0-7, 8 released; 0x10 Square, 0x20 Cross, 0x40 Circle, 0x80 Triangle */
    r[33] = r[37] = 0x80; /* no finger on the touchpad */
    r[53] = 0x15; /* charging, 50% */
    return write(p->fd, &ev, sizeof(ev)) >= 0;
}

/* The cheap pad's report: X Y Z Rx Rz, the hat (8: released), buttons. */
static int usbpad_send(struct pad *p, unsigned char rx, unsigned char rz, unsigned char hat,
                       unsigned short buttons)
{
    struct uhid_event ev = { .type = UHID_INPUT2 };
    unsigned char *r = ev.u.input2.data;
    ev.u.input2.size = 8;
    r[0] = r[1] = r[2] = 0x80;
    r[3] = rx;
    r[4] = rz;
    r[5] = hat;
    r[6] = buttons & 0xff;
    r[7] = buttons >> 8;
    return write(p->fd, &ev, sizeof(ev)) >= 0;
}

/* A controller made through uhid, so its kernel driver reads it as the
 * real one: it pushes the right stick, holds a face button and the left
 * trigger, presses up on the hat, lets go, then stays `seconds` (forever if
 * below 0) and says when it is told to rumble. */
static int fake_pad(int dualsense, int seconds)
{
    struct pad p = { .dualsense = dualsense };
    p.fd = open("/dev/uhid", O_RDWR | O_NONBLOCK);
    if (p.fd < 0)
        return fail("/dev/uhid");
    struct uhid_event ev = { .type = UHID_CREATE2 };
    const unsigned char *rdesc = dualsense ? dualsense_rdesc : usbpad_rdesc;
    ev.u.create2.rd_size = dualsense ? sizeof(dualsense_rdesc) : sizeof(usbpad_rdesc);
    memcpy(ev.u.create2.rd_data, rdesc, ev.u.create2.rd_size);
    strcpy((char *)ev.u.create2.name,
           dualsense ? "Sony Interactive Entertainment DualSense Wireless Controller" : "USB Gamepad");
    ev.u.create2.bus = BUS_USB;
    ev.u.create2.vendor = dualsense ? 0x054c : 0x0079;
    ev.u.create2.product = dualsense ? 0x0ce6 : 0x0006;
    ev.u.create2.version = dualsense ? 0x0111 : 0x0107;
    if (write(p.fd, &ev, sizeof(ev)) < 0)
        return fail("create the controller");
    if (!pad_wait(&p, 1500)) /* the driver probes it, the shell opens it */
        return fail("answer the driver");
    const int ok = dualsense
        ? dualsense_send(&p, 0x80, 0x80, 0, 8, 0) && pad_wait(&p, 200)
            && dualsense_send(&p, 0xff, 0x00, 0xff, 0, 0x80) && pad_wait(&p, 300)
            && dualsense_send(&p, 0x80, 0x80, 0, 8, 0)
        : usbpad_send(&p, 0x80, 0x80, 8, 0) && pad_wait(&p, 200)
            && usbpad_send(&p, 0xff, 0x00, 0, 1 << 2) && pad_wait(&p, 300)
            && usbpad_send(&p, 0x80, 0x80, 8, 0);
    if (!ok)
        return fail("send the controls");
    printf("fake pad sent its controls\n");
    fflush(stdout);
    if (!pad_wait(&p, seconds < 0 ? 1 << 30 : seconds * 1000))
        return fail("answer the driver");
    return 0; /* closing uhid unplugs it */
}

int main(int argc, char **argv)
{
    if ((argc == 2 || argc == 3) && !strcmp(argv[1], "battery"))
        return battery(argc == 3 ? atoi(argv[2]) : -1);
    if ((argc == 2 || argc == 3) && (!strcmp(argv[1], "dualsense") || !strcmp(argv[1], "usbpad")))
        return fake_pad(!strcmp(argv[1], "dualsense"), argc == 3 ? atoi(argv[2]) : -1);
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
