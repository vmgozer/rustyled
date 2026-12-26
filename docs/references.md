# Hardware & Platform References

Authoritative datasheets, specifications, and custom-firmware development resources for the controllers, LED driver ICs, and isolators used (or planned) in **rustyled**.

For acronyms and terminology, see the [Glossary](glossary.md).

## Raspberry Pi 5 (Primary Controller)

- **[Raspberry Pi 5 Hardware Docs](https://www.raspberrypi.com/documentation/computers/raspberry-pi-5.html)** — Official specs, power requirements, and board documentation.
- **[RP1 Peripherals Datasheet (PDF)](https://datasheets.raspberrypi.com/rp1/rp1-peripherals.pdf)** — Low-level register maps, clocks, DMA, and SPI controller specs for the Pi 5 southbridge driving the 40-pin header.
- **[Raspberry Pi GPIO & SPI Docs](https://www.raspberrypi.com/documentation/computers/raspberry-pi.html)** — Header layout, device-tree overlays (`dtparam=spi=on`, `dtoverlay=spi1-1cs`, `spi3-1cs-pi5`, `spi5-1cs`), and interface configuration.
- **[Linux `spidev` Kernel Documentation](https://www.kernel.org/doc/html/latest/spi/spidev.html)** — Userspace SPI interface, `ioctl` options, and `spidev.bufsiz` kernel parameter (`65536` required for contiguous `12,250`-byte 500-LED transfers).
- **Project 4-channel GPIO mapping:** See [Hardware Reference §3](hardware-reference.md) (`SPI0`: GPIO 10 / Pin 19, `SPI1`: GPIO 20 / Pin 38, `SPI3`: GPIO 6 / Pin 31, `SPI5`: GPIO 14 / Pin 8; `SPI2` avoided due to fixed 1.8 kΩ I2C pull-ups) and [Raspberry Pi 5 Setup](raspberry-pi-setup.md).

## Addressable LED & Isolator Datasheets

- **[WS2811 Datasheet (PDF)](http://www.adafruit.com/datasheets/WS2811.pdf)** — WorldSemi external 3-channel LED driver IC (common on 12 V 3-LED-per-pixel strips).
- **[WS2812B Datasheet (PDF)](https://cdn-shop.adafruit.com/datasheets/WS2812B.pdf)** — WorldSemi integrated RGB pixel LED with 800 kHz single-wire NZR timing.
- **[Analog Devices ADuM1201 Product & Datasheet](https://www.analog.com/en/products/adum1201.html)** — Dual-channel magnetic digital isolator (`ARZ`/`BRZ`/`CRZ`); note reversed Ch A / Ch B directions vs. ISO7721.

## Gledopto Elite 4D-EXMU (`GL-C-618WL` / Future ESP32 Controller)

- **[Gledopto Elite 4D-EXMU (`GL-C-618WL`) Product Page](https://gledopto.com/h-pd-64.html)** — Official specs (classic ESP32, RJ45 Ethernet + Wi-Fi, 4 outputs on `GPIO 16/12/4/2`, 15 A max / 20 A fuse, onboard power relay, PDM mic, USB-C UART).
- **[WLED Documentation](https://kno.wled.ge/)** — Stock firmware docs (includes plain DDP `UDP 4048` input and Ethernet configuration for immediate compatibility).
- **[The Rust on ESP Book](https://esp-rs.github.io/book/)** — Official guide for developing custom Rust firmware on ESP32 targets.
- **[`esp-idf-svc` GitHub](https://github.com/esp-rs/esp-idf-svc)** & **[API Docs (`docs.rs`)](https://docs.rs/esp-idf-svc/)** — Safe Rust (`std`) wrappers for ESP-IDF HTTP server, UDP sockets, Wi-Fi/Ethernet, and peripherals.
- **[ESP-IDF RMT Peripheral Docs](https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/peripherals/rmt.html)** — Hardware pulse generator used on ESP32 to drive WS2811/WS2812B strips without CPU bit-banging.
