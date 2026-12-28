# Cross-compilation, simulator & deploy Makefile for rustyled (RPi 5 ARM64 / Cortex-A76)
#
# Auto-detects host architecture and Raspberry Pi model via /proc/device-tree/model:
#   - On Raspberry Pi 5: `make build` / `make run` use native `rpi5-ws28xx`
#   - On dev workstation: `make build` / `make sim` use `sim`; `make rpi5` cross-compiles
#     static ARM64; `make deploy` / `make run` rsync + SSH to $(RPI_HOST)
#
# Override deploy settings on the command line or in an untracked `Makefile.local`, e.g.:
#   make deploy RPI_HOST=vity@rpi5.local RPI_DIR=/home/vity/rustyled

-include Makefile.local

BIN_NAME    ?= rpi5-quad-spi-leds
TARGET_MUSL ?= aarch64-unknown-linux-musl
TARGET_GNU  ?= aarch64-unknown-linux-gnu

RPI_HOST    ?= rpi5-1
RPI_DIR     ?= ~/rustyled

HOST_ARCH   := $(shell uname -m)
RPI_MODEL   := $(shell [ -r /proc/device-tree/model ] && tr -d '\0' < /proc/device-tree/model)
IS_RPI5     := $(findstring Raspberry Pi 5,$(RPI_MODEL))
MODE        ?= $(if $(IS_RPI5),rpi5-ws28xx,sim)

RPI5_FLAGS  := --no-default-features --features rpi5-ws28xx
RPI5_SERVER_FLAGS := --no-default-features --features rpi5-ws28xx,remote
SIM_FLAGS   :=
SIM_SERVER_FLAGS := --features remote

MUSL_RELEASE := target/$(TARGET_MUSL)/release/$(BIN_NAME)
MUSL_DEBUG   := target/$(TARGET_MUSL)/debug/$(BIN_NAME)
GNU_RELEASE  := target/$(TARGET_GNU)/release/$(BIN_NAME)
NATIVE_REL   := target/release/$(BIN_NAME)

.DEFAULT_GOAL := help
.PHONY: help info setup setup-gnu check test build sim sim-release sim-server rpi5 rpi5-server rpi5-debug rpi5-gnu deploy run clean

help: ## Show available targets
	@grep -E '^[a-zA-Z0-9_-]+:.*?## ' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

info: ## Show detected host arch, board model, and active MODE
	@echo "HOST_ARCH : $(HOST_ARCH)"
	@echo "RPI_MODEL : $(if $(RPI_MODEL),$(RPI_MODEL),(none))"
	@echo "MODE      : $(MODE)"
	@echo "RPI_HOST  : $(RPI_HOST)"
	@echo "RPI_DIR   : $(RPI_DIR)"

setup: ## Install the static ARM64 musl Rust target (no C cross-compiler needed)
	rustup target add $(TARGET_MUSL)

setup-gnu: ## Install the ARM64 glibc Rust target (requires gcc-aarch64-linux-gnu)
	rustup target add $(TARGET_GNU)

test: ## Run unit tests (no hardware or display needed)
	cargo test --no-default-features

check: ## Type-check host (sim + rpi5-ws28xx + remote) and RPi 5 (musl)
	cargo check $(SIM_FLAGS)
	cargo check $(RPI5_FLAGS)
	cargo check $(SIM_SERVER_FLAGS)
	cargo check $(RPI5_SERVER_FLAGS)
	cargo check --all-features
	cargo check --target $(TARGET_MUSL) $(RPI5_FLAGS)
	cargo check --target $(TARGET_MUSL) $(RPI5_SERVER_FLAGS)

build: ## Build for detected MODE (native rpi5-ws28xx on Pi 5, sim on workstation)
ifeq ($(MODE),rpi5-ws28xx)
	cargo build --release $(RPI5_FLAGS)
else
	cargo build $(SIM_FLAGS)
endif

sim: ## Run desktop LED matrix simulator (debug)
	cargo run $(SIM_FLAGS) -- $(ARGS)

sim-release: ## Run desktop LED matrix simulator (release)
	cargo run --release $(SIM_FLAGS) -- $(ARGS)

sim-server: ## Run desktop LED matrix simulator as Phase 2 remote server
	cargo run $(SIM_SERVER_FLAGS) -- --serve $(ARGS)

rpi5: ## Cross-compile static release binary for RPi 5 (aarch64-musl, cortex-a76)
	cargo build --release --target $(TARGET_MUSL) $(RPI5_FLAGS)
	@file $(MUSL_RELEASE) 2>/dev/null || true
	@ls -lh $(MUSL_RELEASE)

rpi5-server: ## Cross-compile static ARM64 remote server binary (rpi5-ws28xx + remote)
	cargo build --release --target $(TARGET_MUSL) $(RPI5_SERVER_FLAGS)
	@file $(MUSL_RELEASE) 2>/dev/null || true
	@ls -lh $(MUSL_RELEASE)

rpi5-debug: ## Cross-compile static debug binary for RPi 5 (faster builds)
	cargo build --target $(TARGET_MUSL) $(RPI5_FLAGS)
	@ls -lh $(MUSL_DEBUG)

rpi5-gnu: ## Cross-compile glibc release binary for RPi 5 (needs gcc-aarch64-linux-gnu)
	@command -v aarch64-linux-gnu-gcc >/dev/null 2>&1 || { \
		echo "Error: aarch64-linux-gnu-gcc not found. Install with: sudo apt install gcc-aarch64-linux-gnu"; \
		exit 1; \
	}
	cargo build --release --target $(TARGET_GNU) $(RPI5_FLAGS)
	@file $(GNU_RELEASE) 2>/dev/null || true
	@ls -lh $(GNU_RELEASE)

deploy: rpi5 ## Build and rsync static RPi 5 binary (+ rustyled.toml if present) to $(RPI_HOST):$(RPI_DIR)/
	ssh $(RPI_HOST) "mkdir -p $(RPI_DIR)"
	rsync -avz --progress $(MUSL_RELEASE) $(RPI_HOST):$(RPI_DIR)/$(BIN_NAME)
	@if [ -f rustyled.toml ]; then \
		rsync -avz --progress rustyled.toml $(RPI_HOST):$(RPI_DIR)/rustyled.toml; \
	fi

run: ## Run locally on Pi 5, or deploy & run via SSH from a workstation
ifeq ($(MODE),rpi5-ws28xx)
	cargo build --release $(RPI5_FLAGS)
	./$(NATIVE_REL) $(ARGS)
else
	$(MAKE) deploy
	ssh -t $(RPI_HOST) "chmod +x $(RPI_DIR)/$(BIN_NAME) && $(RPI_DIR)/$(BIN_NAME) $(ARGS)"
endif

clean: ## Remove build artifacts
	cargo clean
