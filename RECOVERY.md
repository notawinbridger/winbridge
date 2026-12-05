# WinBridge — recovery guide (template)

WinBridge never modifies your kernel, initramfs, boot loader or boot entries
unless you run an explicit root command (`winbridge integrate --enable`,
`winbridge kmod install --apply`, `winbridge restore --apply`). This template
explains how to undo everything WinBridge can change, and how to recover a
system that does not boot.

**Make it specific to your machine.** Copy this file to
`/etc/winbridge/RECOVERY.md` and fill in the `<placeholders>`. `winbridge recovery`
prints that file, and `winbridge backup` stores a copy inside every backup. The
exact values come from:

```sh
uname -r; cat /proc/cmdline                 # running kernel, root= parameter
lsblk -o NAME,SIZE,FSTYPE,UUID,MOUNTPOINTS  # disks, root and EFI partitions
findmnt /boot /efi /boot/efi                # where /boot and the ESP are mounted
efibootmgr -v                               # firmware boot entries
```

| Placeholder | Meaning |
|---|---|
| `<ROOT_UUID>` | UUID of the root filesystem |
| `<ESP_UUID>` | UUID of the EFI system partition |
| `<ESP_MOUNT>` | where the ESP is mounted (`/efi`, `/boot/efi` or `/boot`) |
| `<BACKUP>` | backup directory created by `sudo winbridge backup` |

## 1. Create and check a backup

```sh
sudo winbridge backup             # kernels, initramfs, modules, boot loader, ESP, configs
sudo winbridge backup --verify    # checks every file against SHA256SUMS
winbridge backup --list
```

Backups live in `/var/backups/winbridge-kernel-backup/<date>-<kernel>/`, on the
root filesystem, so a live USB can reach them.

## 2. Boot a working kernel

Choose another kernel entry in the boot menu (installing `linux-lts` as a
second kernel is a good fallback). From the GRUB shell (`c`):

```
search --no-floppy --fs-uuid --set=root <ROOT_UUID>
linux /boot/vmlinuz-linux root=UUID=<ROOT_UUID> rw
initrd /boot/initramfs-linux.img
boot
```

If `/boot` is on a separate partition, adjust the paths (`/vmlinuz-linux`) and
the UUID used by `search`.

## 3. Restore from a backup

```sh
winbridge restore --scope all             # dry run: shows every file it would restore
sudo winbridge restore --scope kernel --apply
```

Current files are saved to `<BACKUP>/pre-restore-<time>/` before anything is
overwritten. Then every file is first copied next to its target; if any copy
fails (for example a full `/boot`), the copies are deleted and nothing changes.
Only after all copies are flushed to disk are they renamed into place, so a
restore never mixes an old kernel with a new initramfs or leaves a half-written
file (this needs free space for one extra copy of everything restored on each
target filesystem).
`--apply` refuses a backup directory that is not owned by root or is writable by
group or others, and any file to restore that `SHA256SUMS` does not list. The
available scopes are `kernel`, `grub`, `efi` (`EFI/` and systemd-boot's
`loader/` on the EFI system partition) and `all`.

Manual equivalent, without WinBridge:

```sh
cd <BACKUP> && sudo sha256sum --quiet -c SHA256SUMS && echo OK
sudo cp -a <BACKUP>/boot/vmlinuz-* <BACKUP>/boot/initramfs-* /boot/
sudo pacman -U <BACKUP>/packages/linux-*.pkg.tar.zst     # Arch: reinstall the kernel package
```

## 4. Remove WinBridge's executable handler

```sh
sudo winbridge integrate --disable
```

Without WinBridge:

```sh
echo -1 | sudo tee /proc/sys/fs/binfmt_misc/winbridge
sudo rm -f /etc/binfmt.d/winbridge.conf
[ "$(readlink /etc/binfmt.d/wine.conf)" = /dev/null ] && sudo rm /etc/binfmt.d/wine.conf
sudo systemctl restart systemd-binfmt.service
```

Remove the double-click association with `winbridge integrate --desktop off`.

## 5. Unload and remove the WinBridge kernel module

This applies only if `winbridge kmod install --apply` was run. Check with
`winbridge kmod status` or `lsmod | grep winbridge_binfmt`. Once the module is
gone, `./program.exe` goes to the binfmt_misc rule from section 4 again, if
that rule is still registered.

```sh
winbridge kmod remove             # dry run: lists every step
sudo winbridge kmod remove --apply
```

Without WinBridge:

```sh
sudo modprobe -r winbridge_binfmt                    # unload (an error only means it was not loaded)
sudo dkms remove -m winbridge-binfmt -v 0.10.0 --all  # remove the built module from every kernel
sudo rm -rf /usr/src/winbridge-binfmt-0.10.0          # module sources
sudo rm -f /etc/modules-load.d/winbridge.conf        # stop loading it at boot
```

If `dkms status` shows `winbridge-binfmt/0.10.0: broken`, the source directory
was deleted first, and dkms then refuses to touch that version. Delete the
leftovers by hand:

```sh
sudo rm -rf /var/lib/dkms/winbridge-binfmt
sudo rm -f /usr/lib/modules/*/updates/dkms/winbridge_binfmt.ko*
for k in /usr/lib/modules/*/; do sudo depmod -a "$(basename "$k")"; done
```

**If the module ever stops the system from booting:** in the GRUB menu, select
the entry and press `e`. At the end of the line that starts with `linux`, add

```
module_blacklist=winbridge_binfmt
```

Then boot with `Ctrl-x` or `F10`. The change lasts for that one boot only,
and the kernel will not load the module. After booting, remove the module as
shown above. You can also boot the fallback kernel (section 2), or use a
live USB (section 6) and run the "Without WinBridge" commands inside the
chroot, without `sudo` and without `modprobe -r`.

## 6. Live USB and chroot (Arch Linux)

```sh
mount /dev/disk/by-uuid/<ROOT_UUID> /mnt
mount /dev/disk/by-uuid/<ESP_UUID> /mnt<ESP_MOUNT>
arch-chroot /mnt
# now run the commands from sections 3, 4 and 5 without sudo
exit
umount -R /mnt
reboot
```

## 7. Rebuild the boot loader (GRUB, UEFI)

```sh
grub-install --target=x86_64-efi --efi-directory=<ESP_MOUNT> --boot-directory=/boot --removable
grub-mkconfig -o /boot/grub/grub.cfg
```

`--removable` writes `\EFI\BOOT\BOOTX64.EFI`, which firmware boots without an
NVRAM entry.
