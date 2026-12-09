# Controller access

trgbd uses MSI Mystic Light USB controllers `1462:7d78` and `1462:7d67` through Linux hidraw.
An OpenRGB rule that gives the active desktop user access to that device is
sufficient. Do not run OpenRGB and trgbd at the same time.

If no matching rule is installed, an administrator can install the bundled,
device-specific rule:

```sh
sudo install -Dm644 packaging/60-trgb.rules /etc/udev/rules.d/60-trgb.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw --action=add
```

Use an active local session for the resulting `uaccess` permission. trgbd
itself runs unprivileged as a systemd user service. The user installer does not
change system udev rules.
