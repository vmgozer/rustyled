# Cross-compilation & deploy Makefile for Raspberry Pi 5 (ARM64 / Cortex-A76)
#
# Override deploy settings on the command line or in an untracked `Makefile.local`, e.g.:
#   make deploy RPI_HOST=vity@rpi5.local RPI_DIR=/home/vity/rustyled

-include Makefile.local

BIN_NAME    ?= rpi5-quad-spi-leds
TARGET_MUSL ?= aarch64-unknown-linux-musl
TARGET_GNU  ?= aarch64-unknown-linux-gnu

RPI_HOST    ?= rpi5-1
RPI_DIR     ?= ~/rustyled

MUSL_RELEASE := target/$(TARGET_MUSL)/release/$(BIN_NAME)
MUSL_DEBUG   := target/$(TARGET_MUSL)/debug/$(BIN_NAME)
GNU_RELEASE  := target/$(TARGET_GNU)/release/$(BIN_NAME)

.DEFAULT_GOAL := help
.PHONY: help setup setup-gnu check build rpi5 rpi5-debug rpi5-gnu deploy run clean

help: ## Show available targets
	@grep -E '^[a-zA-Z0-9_-]+:.*?## ' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

setup: ## Install the static ARM64 musl Rust target (no C cross-compiler needed)
	rustup target add $(TARGET_MUSL)

setup-gnu: ## Install the ARM64 glibc Rust target (requires gcc-aarch64-linux-gnu)
	rustup target add $(TARGET_GNU)

check: ## Type-check for both host and RPi 5 (musl)
	cargo check
	cargo check --target $(TARGET_MUSL)

build: ## Build native host binary (debug)
	cargo build

rpi5: ## Cross-compile static release binary for RPi 5 (aarch64-musl, cortex-a76)
	cargo build --release --target $(TARGET_MUSL)
	@file $(MUSL_RELEASE) 2>/dev/null || true
	@ls -lh $(MUSL_RELEASE)

rpi5-debug: ## Cross-compile static debug binary for RPi 5 (faster builds)
	cargo build --target $(TARGET_MUSL)
	@ls -lh $(MUSL_DEBUG)

rpi5-gnu: ## Cross-compile glibc release binary for RPi 5 (needs gcc-aarch64-linux-gnu)
	@command -v aarch64-linux-gnu-gcc >/dev/null 2>&1 || { \
		echo "Error: aarch64-linux-gnu-gcc not found. Install with: sudo apt install gcc-aarch64-linux-gnu"; \
		exit 1; \
	}
	cargo build --release --target $(TARGET_GNU)
	@file $(GNU_RELEASE) 2>/dev/null || true
	@ls -lh $(GNU_RELEASE)

deploy: rpi5 ## Build and rsync static RPi 5 binary to $(RPI_HOST):$(RPI_DIR)/
	ssh $(RPI_HOST) "mkdir -p $(RPI_DIR)"
	rsync -avz --progress $(MUSL_RELEASE) $(RPI_HOST):$(RPI_DIR)/$(BIN_NAME)

run: deploy ## Deploy and run on RPi 5 interactively via SSH
	ssh -t $(RPI_HOST) "chmod +x $(RPI_DIR)/$(BIN_NAME) && $(RPI_DIR)/$(BIN_NAME)"

clean: ## Remove build artifacts
	cargo clean
