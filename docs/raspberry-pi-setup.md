# Raspberry Pi 5 OS Setup

Configure Raspberry Pi OS on the Pi 5 to expose all four hardware SPI buses (`SPI0`, `SPI1`, `SPI3`, `SPI5`) and enlarge the kernel `spidev` DMA buffer so each 12,250-byte LED frame transfers in a single contiguous write without inter-transfer gaps.

## 1. Enable `SPI0`, `SPI1`, `SPI3`, and `SPI5`

Edit `/boot/firmware/config.txt` (`sudo nano /boot/firmware/config.txt`) and add:

```ini
# Enable 4 hardware SPI controllers for 2,000-LED array (500 LEDs/channel)
dtparam=spi=on
dtoverlay=spi1-1cs
dtoverlay=spi3-1cs-pi5
dtoverlay=spi5-1cs
```

> **Note:** Enabling `spi5-1cs` repurposes `GPIO 14`/`15` from `UART0`. Disable the serial console in `sudo raspi-config` if it is currently enabled.

## 2. Expand Kernel `spidev` DMA Buffer Size

Linux defaults `spidev.bufsiz` to `4096` bytes, which is smaller than a 500-LED frame (`12,250` bytes). A split transfer introduces gaps that can prematurely latch WS281x strips.

Edit `/boot/firmware/cmdline.txt` (`sudo nano /boot/firmware/cmdline.txt`) and append `spidev.bufsiz=65536` to the **existing single line** (do not add a newline):

```text
... rootwait quiet splash spidev.bufsiz=65536
```

*(For a single 500-LED / 167-pixel 12 V WS2811 strip, `spidev.bufsiz=32768` is also sufficient.)*

## 3. Reboot & Verify

```bash
sudo reboot
```

After rebooting, confirm all four SPI device nodes exist:

```bash
ls -l /dev/spidev*
# Expected output:
# /dev/spidev0.0  /dev/spidev1.0  /dev/spidev3.0  /dev/spidev5.0
```

## 4. Permissions

Ensure your SSH user belongs to the `spi` group (default for `pi` on Raspberry Pi OS) so the binary can open `/dev/spidev*.0` without `sudo`:

```bash
groups
# If `spi` is missing:
sudo usermod -aG spi "$USER"
```

## Related Docs

- [System Architecture & Timing](architecture.md)
- [Hardware Reference & Schematics](hardware-reference.md)
- [Build & Deploy Guide](../README.md)
