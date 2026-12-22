# Galvanically Isolated Raspberry Pi SPI to 12V WS2811 Controller

**Hardware Reference & Physical Design Guide • Rev 4**

Wiring Schematic, Physical Layout & Signal Integrity, Pinout Checklist, BOM, Power Budget & Python SPI Setup for **500 LEDs (167 addressable 3-LED pixels)** on a **12V WS2811** strip.

---

## 1. Wiring Schematic (Raspberry Pi → ADuM1201 → 12V WS2811)

This design uses an **Analog Devices ADuM1201** dual-channel magnetic digital isolator to bridge the **3.3V Raspberry Pi SPI** output to a **5V isolated logic domain** while keeping `GND1` and `GND2` completely separated. The Raspberry Pi is powered from its own dedicated USB-C power adapter, and the 12V PSU relies on its built-in main/12V rail overcurrent fusing.

![Wiring schematic showing Raspberry Pi with separate USB-C power adapter connected across ADuM1201 isolation barrier to 12V-to-5V buck converter, 12V PSU, 68 ohm damping resistor, and 12V WS2811 LED strip](schematics.jpg)

*Figure 1: Galvanically isolated SPI interface, including source damping resistor `R0` (`33 Ω`) between RPi Pin 19 (`MOSI`) and `ADuM1201` Pin 3 (`VIB`). Physically tie unused input Pin 7 (`VIA`) directly to `GND2` on your board and keep `GND1` and `GND2` strictly separated.*

> **Critical ADuM1201 Channel Routing & Termination Note:** Unlike the ISO7721, the ADuM1201 reverses channel directions. Channel B routes from Side 1 → Side 2 (**`VIB` Pin 3 → `VOB` Pin 6**), while Channel A routes from Side 2 → Side 1 (**`VIA` Pin 7 → `VOA` Pin 2**). Always feed Raspberry Pi MOSI into **Pin 3 (`VIB`)**, take the 5V LED data output from **Pin 6 (`VOB`)** through a **68 Ω** damping resistor, tie unused input **Pin 7 (`VIA`)** directly to **`GND2`**, and leave **Pin 2 (`VOA`)** unconnected.

---

## 2. ADuM1201 Pin-by-Pin Checklist

| Pin | Symbol | Domain | Connection & Engineering Notes |
| :--- | :--- | :--- | :--- |
| **Pin 1** | `VDD1` | Pi (3.3V) | Connect to Raspberry Pi Pin 1 (`+3.3V`); decouple with `C1` (0.1 µF) to `GND1` within 5 mm of the IC. |
| **Pin 2** | `VOA` | Pi (3.3V) | Side 1 output for unused reverse Channel A — leave unconnected (`NC`). |
| **Pin 3** | `VIB` | Pi (3.3V) | Side 1 input for forward Channel B — connect to Raspberry Pi `GPIO 10` (Pin 19 / SPI0 MOSI) through a **`33 Ω` series damping resistor (`R0`)** placed close to the Pi pin. |
| **Pin 4** | `GND1` | Pi (GND) | Connect to Raspberry Pi `GND` (Pin 6). Never tie to `GND2`. |
| **Pin 5** | `GND2` | LED (GND) | Connect to 12V PSU `GND`, buck converter `IN-` / `OUT-`, and LED strip `GND`. |
| **Pin 6** | `VOB` | LED (5V) | Side 2 isolated 5V output — route through series resistor `R1` (`68 Ω`) to first WS2811 `DIN`. |
| **Pin 7** | `VIA` | LED (5V) | Side 2 input for unused Channel A — tie directly to `GND2` at the IC so the CMOS input never floats. |
| **Pin 8** | `VDD2` | LED (5V) | Connect to `+5V_ISO` from fixed 12V-to-5V buck converter; decouple with `C2` (0.1 µF) to `GND2` within 5 mm. |

---

## 3. Physical Layout, Isolation & Signal Integrity Guidelines

- **Isolation Barrier Creepage & Clearance:** Maintain at least **2.5 mm to 4 mm** of uninterrupted physical air gap/board clearance directly beneath `U1` between Pins 1–4 (`GND1` domain) and Pins 5–8 (`GND2` domain). Do not route traces, copper pours, or mounting hardware across this boundary.
- **Independent Raspberry Pi Power:** Power the Raspberry Pi exclusively from its own isolated **5V/3A USB-C wall adapter**. Powering the Pi from the 12V LED PSU without an isolated DC-DC converter bridges `GND1` and `GND2` and defeats galvanic isolation.
- **Source & Output Series Impedance Matching:**
  - Place `R0` (`33 Ω`) right at Raspberry Pi Pin 19 (`GPIO 10 / MOSI`) before the feed wire/cable to `ADuM1201` Pin 3 (`VIB`) to damp fast GPIO edge reflections.
  - Place `R1` (`68 Ω`) immediately adjacent to ADuM1201 Pin 6 (`VOB`). At the 800 kHz WS2811 bit rate (~300–400 ns pulse widths), `68 Ω` damps transmission-line ringing without slowing rising/falling edges.
- **Data & Ground Return Pairing:** Route the `5V Data` wire from `R1` to the first pixel's `DIN` twisted together or side-by-side with a dedicated `GND2` reference wire from Pin 5 / buck converter `OUT-`. Keep this single-ended data run as short as possible (ideally under **30 cm / 1 ft**).
- **Bulk Capacitor Placement:** Mount `C3` (`1000 µF`, ≥25V) physically close to the LED strip's power entry pads (`+12V` and `GND2`) rather than back at the PSU to absorb local PWM current transients.
- **PSU Overcurrent Protection & Mains Separation:** Because the selected 12V power supplies include internal main and 12V-rail fuses, external inline blade fuses are omitted. Keep mains AC wiring (`L`, `N`, `PE`) physically separated and strain-relieved from low-voltage 12V/5V and Pi logic wiring, and allow adequate airflow around the enclosed PSU casing.

### 3.1 Calculating `R0` (Source Damping Resistor) for the 2 m Cable

For source series termination matching the Raspberry Pi 5 RP1 GPIO driver ($R_{\text{out}} \approx 20\text{–}45\ \Omega$, typically ~25 Ω at higher drive strength) to the cable's characteristic impedance ($Z_0$):

$$R_0 = Z_0 - R_{\text{out}}, \qquad Z_0 = \sqrt{\frac{L'}{C'}} = \frac{1}{v_p \cdot C'}$$

where $v_p = \dfrac{c}{\sqrt{\varepsilon_r}}$ ($c = 3\times 10^8\ \text{m/s}$) and $C'$ is the datasheet single-ended capacitance per meter (*conductor-to-other + shield*).

| Cable (2 m run) | Insulation / $v_p$ | $C'$ (cond-to-shield) | $C_{\text{2m}}$ (+ ~5 pF `VIB`) | Estimated $Z_0$ | One-way delay $t_d$ |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **Belden 9770** (foil+drain) | PP ($\varepsilon_r \approx 2.25$, $v_p \approx 0.66c$) | `200 pF/m` (`60 pF/ft`) | `~405 pF` | **~25 Ω** *(~50 Ω cond-to-cond)* | **~10.1 ns** |
| **Belden 9939** (foil+braid+drain) | Semi-rigid PVC ($\varepsilon_r \approx 3.2$, $v_p \approx 0.56c$) | `220 pF/m` (`67 pF/ft`) | `~445 pF` | **~27 Ω** *(~50 Ω cond-to-cond)* | **~11.9 ns** |

Because round-trip delay ($2t_d \approx 20\text{–}24\ \text{ns}$) exceeds the RP1 GPIO edge rise time ($t_r \approx 1\text{–}3\ \text{ns}$), the 2 m run behaves as a transmission line. Check the RC rise-time ceiling at **6.4 MHz** (`156.25 ns` SPI bit period, `312.5 ns` `'0'` pulse):

$$\tau = (R_{\text{out}} + R_0) \cdot C_{\text{total}}, \qquad t_r\,(10\%\text{–}90\%) \approx 2.2\,\tau$$

For **Belden 9770** ($C_{\text{total}} \approx 405\ \text{pF}$) with $R_{\text{out}} \approx 25\ \Omega$ and $R_0 = 33\ \Omega$:

$$\tau = (25 + 33)\ \Omega \times 405\ \text{pF} \approx 23.5\ \text{ns}, \qquad t_r \approx 2.2 \times 23.5\ \text{ns} \approx 52\ \text{ns}$$

- **Default:** Use **`R0 = 33 Ω`** (safe, slightly overdamped with no ringing).
- **Tuning:** Drop to **`22 Ω`** (or `15 Ω`) if a scope shows overly slow rising edges at `ADuM1201` Pin 3 (`VIB`). Avoid exceeding `47 Ω–68 Ω` on the 2 m cable run.

---

## 4. Bill of Materials (BOM)

| Ref | Component / Part | Qty | Key Electrical Ratings | Recommended Parts / Notes |
| :--- | :--- | :--- | :--- | :--- |
| `U1` | Digital Isolator IC | 1 | 3.0V–5.5V dual-supply, ≥10 Mbps, 2.5 kVrms | Analog Devices ADuM1201BRZ or CRZ (SOIC-8 + adapter board) |
| `U2` | 12V-to-5V Buck Converter | 1 | Input 7V–28V, Fixed 5.0V out, ≥100 mA | Pololu D24V5F5 (500 mA) or fixed-5V MP1584 module (avoid trimpots) |
| `C1`, `C2` | Ceramic Decoupling Cap | 2 | 0.1 µF (100 nF), ≥16V, X7R or X5R | Place within 5 mm of `U1` Pins 1–4 and Pins 8–5 |
| `C3` | Bulk Electrolytic Cap | 1 | 1000 µF, ≥25V (low-ESR radial) | Across `+12V` and `GND2` right at the strip feed |
| `R0` | Source Damping Resistor | 1 | 33 Ω, 1/4W, 1%–5% | Metal film; solder close to RPi Pin 19 (`GPIO 10 / MOSI`) before `U1` Pin 3 (`VIB`) |
| `R1` | Series Damping Resistor | 1 | 68 Ω (47 Ω–100 Ω acceptable), 1/4W, 5% | Metal or carbon film; solder directly at ADuM1201 Pin 6 (`VOB`) |
| `PSU1` | 12V DC Power Supply | 1 | 12V DC regulated, 12.5A–15A (150W–180W) | Mean Well LRS-150-12 or LRS-200-12 (with built-in PSU fusing) |
| `PSU2` | Raspberry Pi Power Adapter | 1 | 5.0V / 5.1V DC, 3.0A USB-C | Dedicated isolated wall supply for Raspberry Pi only |
| `LED1` | 12V WS2811 LED Strip | 1 | 12V DC, 500 LEDs (167 addressable 3-LED ICs) | 800 kHz single-wire NZR data (5V TTL logic on `DIN`) |
| `W1` | Power Injection Wire | — | 16 AWG – 18 AWG stranded copper | Twin-lead red/black for start (`LED 1`), middle (`LED ~250`), and end (`LED 500`) |

---

## 5. 500-LED 12V Power Budget & Injection Guidelines

On 12V WS2811 strips, LEDs are wired in series triplets (3 LEDs per WS2811 IC), yielding **167 addressable pixels** for **500 LEDs**. Each 3-LED pixel draws ~60 mA at 12V on 100% full white, while the ADuM1201 secondary side draws under 5 mA at 5V.

| Operating Mode | Current / 3-LED Px | Total Current (500 LEDs) | Total Power | PSU Sizing |
| :--- | :--- | :--- | :--- | :--- |
| **100% Full White (Worst Case)** | ~60 mA | ~10.0 A | ~120 W | 12V 12.5A–15A |
| **Typical Mixed Animations** | ~25–35 mA | ~4.2–5.8 A | ~50–70 W | 12V 8.5A–10A |
| **Idle / All Black (Quiescent)** | ~1–2 mA | ~0.17–0.33 A | ~2–4 W | — |
| **Isolated 5V Rail (ADuM1201)** | — | < 0.005 A (5 mA) | < 0.025 W | ≥100 mA buck |

**Power Injection Points:** Run twin-lead 16–18 AWG `+12V` and `GND2` wires from the PSU to the **start (`LED 1`)**, **middle (`LED ~250`)**, and **end (`LED 500`)** of the strip to split current to ~3.3 A per feed and eliminate voltage drop or warm-white color shifting.

---

## 6. Raspberry Pi SPI Configuration & Python Test Code

Enable the hardware SPI interface, expand the kernel SPI buffer if driving more than 170 pixels, and install CircuitPython NeoPixel SPI:

```bash
sudo raspi-config nonint do_spi 0
# For >170 pixels, append spidev.bufsiz=32768 to /boot/firmware/cmdline.txt and reboot
python3 -m venv ~/led-env && source ~/led-env/bin/activate
pip install adafruit-blinka adafruit-circuitpython-neopixel-spi
```

```python
import board
import neopixel_spi as neopixel

NUM_PIXELS = 167  # 500 LEDs / 3 LEDs per WS2811 IC on a 12V strip
spi = board.SPI()
pixels = neopixel.NeoPixel_SPI(
    spi, NUM_PIXELS, pixel_order=neopixel.RGB, auto_write=False
)

pixels.fill((255, 0, 0))  # Solid red test
pixels.show()
```
