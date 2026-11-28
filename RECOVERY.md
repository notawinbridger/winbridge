# WinBridge — recovery guide (template)

WinBridge never modifies your kernel, initramfs, boot loader or boot entries
unless you run an explicit root command (`winbridge integrate --enable`,
`winbridge restore --apply`). This template explains how to undo everything
WinBridge can change, and how to recover a system that does not boot.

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
overwritten. The available scopes are `kernel`, `grub`, `efi` and `all`.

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

## 5. Live USB and chroot (Arch Linux)

```sh
mount /dev/disk/by-uuid/<ROOT_UUID> /mnt
mount /dev/disk/by-uuid/<ESP_UUID> /mnt<ESP_MOUNT>
arch-chroot /mnt
# now run the commands from sections 3 and 4 without sudo
exit
umount -R /mnt
reboot
```

## 6. Rebuild the boot loader (GRUB, UEFI)

```sh
grub-install --target=x86_64-efi --efi-directory=<ESP_MOUNT> --boot-directory=/boot --removable
grub-mkconfig -o /boot/grub/grub.cfg
```

`--removable` writes `\EFI\BOOT\BOOTX64.EFI`, which firmware boots without an
NVRAM entry.
