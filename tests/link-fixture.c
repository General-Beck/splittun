// Guest-only link fixtures for Linux TUN and PPP route discovery.
#include <linux/if.h>
#include <linux/if_tun.h>
#include <linux/ppp-ioctl.h>
#include <fcntl.h>
#include <sys/ioctl.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>

static void tun(const char *name) {
    struct ifreq req = {.ifr_flags = IFF_TUN | IFF_NO_PI};
    snprintf(req.ifr_name, IFNAMSIZ, "%s", name);
    int fd = open("/dev/net/tun", O_RDWR);
    if (fd < 0 || ioctl(fd, TUNSETIFF, &req) < 0) {perror("tun"); exit(1);}
}
int main(void) {
    if (access("/vm-splittun/isolated", F_OK) || !getenv("SPLITTUN_QEMU_TEST")) return 99;
    tun("oc0");
    tun("xray0");
    int unit = 0;
    int fd = open("/dev/ppp", O_RDWR);
    if (fd < 0 || ioctl(fd, PPPIOCNEWUNIT, &unit) < 0) {perror("PPP"); return 1;}
    for (;;) pause();
}
