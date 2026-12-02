/* Smoke fixture: make the evdev nodes a Bluetooth remote and a USB pad
 * would expose. Run inside the QEMU guest with access to /dev/uinput. */
#include <fcntl.h>
#include <linux/uinput.h>
#include <stdio.h>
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

int main(int argc, char **argv)
{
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
