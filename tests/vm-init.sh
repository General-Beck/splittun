#!/bin/sh
export PATH=/usr/local/bin:/usr/bin:/usr/sbin:/bin:/sbin
mount -t devtmpfs devtmpfs /dev
exec </dev/console >/dev/console 2>&1
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t cgroup2 cgroup2 /sys/fs/cgroup
export SPLITTUN_QEMU_TEST=1
if /bin/bash /vm-splittun/test; then
    echo SPLITTUN_VM_OK
else
    echo SPLITTUN_VM_FAILED
fi
poweroff -f
