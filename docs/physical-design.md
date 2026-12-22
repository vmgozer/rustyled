# Physical Design, Isolation & Cabling

Layout rules, galvanic isolation constraints, shielded cable assembly, strain relief, signal integrity, and power injection guidelines.

## 1. Galvanic Isolation & Grounding Rules

- **Isolation Barrier Creepage & Clearance:** Maintain at least **2.5 mm to 4 mm** of uninterrupted physical air gap or board clearance directly beneath `U1` (`ADuM1201`) between Pins 1–4 (`GND1` domain) and Pins 5–8 (`GND2` domain). Do not route traces, copper pours, or mounting hardware across this boundary.
- **Never Bridge `GND1` and `GND2`:** Keep the Raspberry Pi 5 ground (`GND1`) completely isolated from the LED power supply ground (`GND2`).
- **Independent Raspberry Pi Power:** Power the Raspberry Pi exclusively from its own isolated **5 V / 3 A USB-C wall adapter**. Powering the Pi from the 12 V LED PSU without an isolated DC-DC converter bridges `GND1` and `GND2` and defeats galvanic isolation.
- **Single-End Shield Grounding:** Terminate each cable's drain wire/braid to Raspberry Pi 5 `GND` **at the Pi side only**. At the `ADuM1201` end, trim the foil/braid/drain wire flush with the outer jacket and seal with heat shrink so no ground loop forms.

## 2. Signal Integrity & Component Placement

- **Source & Output Series Damping:**
  - Place a **`33 Ω` resistor** right at each Raspberry Pi 5 `MOSI` output to damp fast RP1 GPIO edge reflections driving the 2 m cable.
  - Place the output damping resistor (`33 Ω–68 Ω`) immediately adjacent to `ADuM1201` Pin 6 (`VOB`). At the 800 kHz WS2811/WS2812B bit rate (~300–400 ns pulses), `68 Ω` damps ringing without slowing edges.
- **Decoupling & Bulk Capacitors:**
  - Place `0.1 µF` ceramic bypass caps within **5 mm** of `U1` Pins 1–4 (`VDD1`–`GND1`) and Pins 8–5 (`VDD2`–`GND2`).
  - Place a **`10 µF` bulk cap** across `VDD1`–`GND1` at each far-end isolator module to prevent `+3.3VDD` droop across the 2 m cable inductance.
  - Mount **`C3` (`1000 µF`, ≥25 V low-ESR)** physically close to each LED strip's power entry pads (`+12V` and `GND2`) rather than back at the PSU to absorb local PWM current transients.
- **Data & Ground Return Pairing:** Route the `5V Data` wire from `R1` to the first pixel's `DIN` twisted together or side-by-side with a dedicated `GND2` reference wire from Pin 5 / buck converter `OUT-`. Keep this single-ended output run as short as possible (ideally **under 30 cm / 1 ft**).

## 3. Cable Assembly (Belden 9770 / 9939)

1. **Strip outer jacket:** Score `25–30 mm` (`1–1.2 in`) back from the end without nicking the braid/foil underneath, then slide off the jacket.
2. **Source end (Raspberry Pi 5 side):**
   - *Belden 9770 (foil + drain wire):* Fold the foil back slightly or trim flush, twist the 22 AWG drain wire together with the Black `GND1` wire inside a twin ferrule, and seal the jacket transition with **3:1 adhesive-lined heat shrink**.
   - *Belden 9939 (foil + braid + drain wire):* Trim the outer copper braid and foil completely flush with the jacket edge, slide a collar of adhesive heat shrink over the cut edge so stray strands cannot short to signal pins, and use the integrated 22 AWG drain wire for `GND1`.
3. **Far end (`ADuM1201` side):** Cut the foil, braid, and drain wire **completely flush** at the outer jacket edge and cover the transition with adhesive-lined heat shrink.

## 4. Mechanical Strain Relief

- **Enclosed Raspberry Pi 5 Case (Cleanest):** Mount four **GX12 3-pin panel-mount aviation connectors** on the enclosure wall. Fold the cable's braid/drain wire backward over the outer jacket, wrap with one turn of conductive copper tape, and tighten the GX12 plug's rear two-screw clamp directly over it—this locks the cable mechanically and bonds the shield to the metal shell.
- **Open Bench / Screw-Terminal HAT:** Use a **GPIO screw-terminal breakout HAT** and clamp each cable's outer jacket to the Pi's M2.5 corner brass standoffs using **5 mm (3/16") nylon P-clips**.
- **Far-End Enclosure:** Pass each cable into the isolator box through a **PG7 nylon cable gland** (`3.5–6.5 mm` clamping range) so pulling the cable never stresses the `ADuM1201` solder joints.

## 5. Power Injection & Mains Safety

- **Power Injection Points (per 500-LED 12 V strip):** Run twin-lead 16–18 AWG `+12V` and `GND2` wires from the PSU to the **start (LED 1)**, **middle (LED ~250)**, and **end (LED 500)** of the strip to split current to ~3.3 A per feed and eliminate voltage drop or warm-white color shifting.
- **PSU Overcurrent Protection & Mains Separation:** Mean Well LRS-150-12 / LRS-200-12 units include internal main and 12 V-rail fusing, so external inline blade fuses are omitted in the Rev 4 reference. Keep mains AC wiring (`L`, `N`, `PE`) physically separated and strain-relieved from low-voltage 12 V / 5 V and Pi logic wiring, and leave adequate airflow around the enclosed PSU casing.

## Related Docs

- [Hardware Reference & Schematics](hardware-reference.md)
- [System Architecture & Timing](architecture.md)
- [Single-Channel Reference (Rev 4)](rpi-led-schematics-latex.md)
