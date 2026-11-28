# Spike safety and rollback

Every spike touching the kernel or display stack must be **non-persistent**: a reboot restores the original state.

## Ground rules

- Only in-tree, signed modules (`vkms`). No DKMS, no out-of-tree drivers, no MOK or Secure Boot changes.
- Never edit `/etc/modules-load.d`, `/etc/modprobe.d`, initramfs, GRUB, udev rules or `~/.config/cosmic*` during a spike.
- Every `sudo` command is run by the owner, or with their explicit approval.

## Pre-flight (before S1)

1. Save all work and close important apps.
2. Check that a TTY login works: Ctrl+Alt+F3, log in, then Ctrl+Alt+F1 (or F2) to return.
3. Note the current outputs: `cosmic-randr list > ~/setu-randr-before.txt`.

## Rollback, from least to most drastic

```sh
# 1. Remove the virtual device (configfs)
echo 0 | sudo tee /sys/kernel/config/vkms/setu0/enabled
sudo find /sys/kernel/config/vkms/setu0 -type l -delete
sudo rmdir /sys/kernel/config/vkms/setu0/{planes/*,crtcs/*,encoders/*,connectors/*} /sys/kernel/config/vkms/setu0
# 2. Unload the module
sudo rmmod vkms
# 3. If the desktop is unusable: switch to a TTY (Ctrl+Alt+F3), run 1–2, then
sudo systemctl restart cosmic-greeter    # ends the session
# 4. Last resort
sudo reboot                              # nothing persists, so the system comes back unchanged
```

**Worst realistic outcome:** cosmic-comp crashes or a screen goes black, and the session is lost. Nothing on disk changes.
