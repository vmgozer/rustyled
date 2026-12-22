# Hardware Reference & Schematics

Schematics, Raspberry Pi 5 header mapping, ADuM1201 pinout checklist, bill of materials (BOM), and 12V WS2811 power budget.

> **Variant Note:** This repository consolidates two closely related hardware notes:
>
> - **4-channel RPi 5 reference (2,000 LEDs):** Uses `ADuM1201ARZ` (1 Mbps grade; `BRZ`/`CRZ` are drop-in upgrades), `33 Ω` source resistors at the Pi, `33 Ω–68 Ω` output resistors at each isolator, and 2 m shielded cables.
> - **Single-channel Rev 4 reference (500 LEDs / 167 3-LED pixels on 12V WS2811):** Uses `ADuM1201BRZ`/`CRZ` (≥10 Mbps), `R0` (`33 Ω`) + `R1` (`68 Ω`) damping resistors, and a fixed 12V-to-5V buck converter for `VDD2`. See [rpi-led-schematics-latex.md](rpi-led-schematics-latex.md).

## 1. Single-Channel Schematic (Repeat ×4 for 2,000 LEDs)

![Single-Channel Galvanically Isolated SPI Schematic](images/single-channel-schematic.svg)

> **Critical ADuM1201 Channel Routing Note:** Unlike the ISO7721, the ADuM1201 reverses channel directions between sides.
>
> - **Channel B** routes Side 1 → Side 2 (**`VIB` Pin 3 → `VOB` Pin 6**) — use this for MOSI → LED data.
> - **Channel A** routes Side 2 → Side 1 (**`VIA` Pin 7 → `VOA` Pin 2**) — tie **`VIA` (Pin 7)** directly to **`GND2` (Pin 5)** so the CMOS input never floats, and leave **`VOA` (Pin 2)** unconnected (`NC`).

## 2. ADuM1201 Pin-by-Pin Checklist

| Pin | Symbol | Domain | Connection & Engineering Notes |
| :---: | --- | --- | --- |
| **1** | `VDD1` | Pi (3.3 V) | Connect to Raspberry Pi `+3.3V` (Pin 1 or Pin 17); decouple with `0.1 µF` ceramic cap to `GND1` within 5 mm of the IC (plus `10 µF` bulk cap at the end of a 2 m cable). |
| **2** | `VOA` | Pi (3.3 V) | Side 1 output for unused reverse Channel A — leave unconnected (`NC`). |
| **3** | `VIB` | Pi (3.3 V) | Side 1 input for forward Channel B — connect to Raspberry Pi SPI `MOSI` (through `33 Ω` source resistor on 2 m cable runs). |
| **4** | `GND1` | Pi (GND) | Connect to Raspberry Pi `GND`. **Never tie to `GND2`.** |
| **5** | `GND2` | LED (GND) | Connect to isolated LED PSU `GND`, buck converter `IN-` / `OUT-` (if using 12 V LEDs), and LED strip `GND`. |
| **6** | `VOB` | LED (5 V) | Side 2 isolated 5 V output — route through series damping resistor (`33 Ω–68 Ω`) to first pixel `DIN`. |
| **7** | `VIA` | LED (5 V) | Side 2 input for unused Channel A — tie directly to `GND2` at the IC so the CMOS input never floats. |
| **8** | `VDD2` | LED (5 V) | Connect to isolated `+5V_ISO` supply (e.g., fixed 12V-to-5V buck converter on 12 V strips); decouple with `0.1 µF` to `GND2` within 5 mm. |

## 3. 4-Channel Raspberry Pi 5 Header Mapping

Avoid `SPI2` (`GPIO 2`/`3`) because those pins have fixed 1.8 kΩ I2C pull-up resistors on the Raspberry Pi 5. Use `SPI0`, `SPI1`, `SPI3`, and `SPI5`:

| SPI Channel | Linux Device | RPi 5 `MOSI` Pin | Source Resistor | Core 1 (White) | Core 2 (Black / `GND1`) | Core 3 (Red / `+3.3VDD`) | Shield / Drain | Target Isolator |
| --- | --- | --- | :---: | --- | --- | --- | --- | --- |
| **Ch 1 (`SPI0`)** | `/dev/spidev0.0` | **GPIO 10** (Pin 19) | `33 Ω` | `VIB` (Pin 3) | RPi **Pin 20** (`GND`) | RPi **Pin 1** (`3V3`) | Tie to **Pin 20** only | Isolator #1 (LEDs 0–499) |
| **Ch 2 (`SPI1`)** | `/dev/spidev1.0` | **GPIO 20** (Pin 38) | `33 Ω` | `VIB` (Pin 3) | RPi **Pin 39** (`GND`) | RPi **Pin 1** (`3V3`) | Tie to **Pin 39** only | Isolator #2 (LEDs 500–999) |
| **Ch 3 (`SPI3`)** | `/dev/spidev3.0` | **GPIO 6** (Pin 31) | `33 Ω` | `VIB` (Pin 3) | RPi **Pin 30** (`GND`) | RPi **Pin 17** (`3V3`) | Tie to **Pin 30** only | Isolator #3 (LEDs 1000–1499) |
| **Ch 4 (`SPI5`)** | `/dev/spidev5.0` | **GPIO 14** (Pin 8) | `33 Ω` | `VIB` (Pin 3) | RPi **Pin 6** (`GND`) | RPi **Pin 17** (`3V3`) | Tie to **Pin 6** only | Isolator #4 (LEDs 1500–1999) |

## 4. Bill of Materials (BOM)

### 4-Channel 2,000-LED Build

| Qty | Component | Specification / Recommended Part | Purpose |
| :---: | --- | --- | --- |
| **1** | Single-Board Computer | Raspberry Pi 5 (2 GB / 4 GB / 8 GB) | Host controller running 4× hardware SPI DMA |
| **4** | Galvanic Isolator IC | Analog Devices `ADuM1201ARZ` (SOIC-8) *(or drop-in `BRZ`/`CRZ`)* | Galvanic isolation + 3.3 V-to-5 V level shifting |
| **4** | 3-Conductor Shielded Cable | **Belden 9770** (22 AWG, 3.68 mm OD, foil+drain) or **Belden 9939** (22 AWG, foil+braid+drain), 2 m each | Low-capacitance 2 m signal & 3.3 V power runs |
| **4** | Source Series Resistors | `33 Ω` (1/4 W or 0805 SMD, 1%) | Damps fast RP1 GPIO edge reflections at RPi 5 outputs |
| **4** | Output Series Resistors | `33 Ω–68 Ω` (1/4 W or 0805 SMD, 1%) | Damps ringing between `ADuM1201` `VOB` and LED `DIN` |
| **4** | Primary Bulk Capacitors | `10 µF` (16 V+ X5R/X7R ceramic or tantalum) | Prevents `+3.3VDD` droop across 2 m cable inductance |
| **8** | Bypass Capacitors | `0.1 µF` (100 nF, 50 V X7R ceramic) | High-frequency decoupling on `VDD1` (×4) and `VDD2` (×4) |
| **4** | Connector Pairs (optional) | GX12 3-pin aviation plugs or GPIO screw-terminal HAT + 5 mm P-clips | Mechanical strain relief & shield grounding |
| **1+** | Isolated LED PSU(s) | 5 V or 12 V DC PSU(s) sized for 2,000 LEDs (e.g., 60 A–120 A total for 5 V strips) + fixed 12V→5V buck for `VDD2` if using 12 V strips | Isolated secondary power (`VDD2` / `GND2`) |

### Single-Channel 12 V WS2811 Reference (500 LEDs / 167 Pixels — Rev 4)

Per-strip components from [rpi-led-schematics-latex.md](rpi-led-schematics-latex.md):

| Ref | Component | Qty | Key Electrical Ratings | Recommended Parts / Notes |
| --- | --- | :---: | --- | --- |
| `U1` | Digital Isolator IC | 1 | 3.0 V–5.5 V dual-supply, ≥10 Mbps, 2.5 kVrms | Analog Devices `ADuM1201BRZ` or `CRZ` (SOIC-8 + adapter board) |
| `U2` | 12V-to-5V Buck Converter | 1 | Input 7 V–28 V, fixed 5.0 V out, ≥100 mA | Pololu D24V5F5 (500 mA) or fixed-5V MP1584 module (avoid trimpots) |
| `C1`, `C2` | Ceramic Decoupling Cap | 2 | `0.1 µF` (100 nF), ≥16 V, X7R or X5R | Place within 5 mm of `U1` Pins 1–4 and Pins 8–5 |
| `C3` | Bulk Electrolytic Cap | 1 | `1000 µF`, ≥25 V (low-ESR radial) | Across `+12V` and `GND2` right at the strip feed |
| `R1` | Series Damping Resistor | 1 | `68 Ω` (`47 Ω–100 Ω` acceptable), 1/4 W, 5% | Solder directly at `ADuM1201` Pin 6 (`VOB`) |
| `PSU1` | 12 V DC Power Supply | 1 | 12 V DC regulated, 12.5 A–15 A (150 W–180 W) | Mean Well LRS-150-12 or LRS-200-12 (built-in PSU fusing) |
| `PSU2` | Raspberry Pi Power Adapter | 1 | 5.0 V / 5.1 V DC, 3.0 A USB-C | Dedicated isolated wall supply for Raspberry Pi only |
| `LED1` | 12 V WS2811 LED Strip | 1 | 12 V DC, 500 LEDs (167 addressable 3-LED ICs) | 800 kHz single-wire NZR data (5 V TTL logic on `DIN`) |
| `W1` | Power Injection Wire | 3 runs | 16–18 AWG stranded copper | Twin-lead red/black for start (LED 1), middle (LED ~250), end (LED 500) |

## 5. Power Budget (Per 500-LED 12 V WS2811 Strip)

On 12 V WS2811 strips, LEDs are wired in series triplets (3 LEDs per WS2811 IC), yielding **167 addressable pixels** for **500 LEDs**. Each 3-LED pixel draws ~60 mA at 12 V on 100% full white, while the ADuM1201 secondary side draws under 5 mA at 5 V.

| Operating Mode | Current / 3-LED Pixel | Total Current (500 LEDs) | Total Power | PSU Sizing |
| --- | :---: | :---: | :---: | --- |
| **100% Full White (Worst Case)** | ~60 mA | ~10.0 A | ~120 W | 12 V 12.5 A–15 A |
| **Typical Mixed Animations** | ~25–35 mA | ~4.2–5.8 A | ~50–70 W | 12 V 8.5 A–10 A |
| **Idle / All Black (Quiescent)** | ~1–2 mA | ~0.17–0.33 A | ~2–4 W | — |
| **Isolated 5 V Rail (`ADuM1201`)** | — | < 5 mA | < 0.025 W | ≥100 mA buck |

*(For 4× 12 V strips = 2,000 LEDs, multiply strip current and power by 4. The default firmware in [`src/main.rs`](../src/main.rs) caps HSV value at `48/255` (~19%) for safe bench testing.)*

## Related Docs

- [Physical Design & Cabling](physical-design.md)
- [System Architecture & Timing](architecture.md)
- [Single-Channel Reference (Rev 4)](rpi-led-schematics-latex.md)
