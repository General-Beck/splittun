#!/bin/bash
# Fixed catalog only in the RAM disk. There is no systemd manager in the guest.
[[ -f /vm-splittun/targets && -f /vm-splittun/isolated ]] || exit 99
[[ $1 == show && ${!#} == '*.service' ]] || exit 1
for name in lab.service ssh.service; do
    printf 'Id=%s\nActiveState=active\nSubState=running\nControlGroup=/system.slice/%s\n\n' "$name" "$name"
done
