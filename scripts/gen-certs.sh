#!/usr/bin/env bash
# Generates a private CA + server cert (SANs: 127.0.0.1, localhost, rpi5-1)
# + client cert for rustyled Phase 2 mutual TLS (mTLS 1.3).
#
# Output lives in git-ignored `secrets/` with restrictive permissions:
#   secrets/ (0700), *.key (0600), *.crt (0644)

set -euo pipefail

OUT_DIR="${1:-secrets}"
DAYS="${DAYS:-3650}"

mkdir -p "$OUT_DIR"
chmod 700 "$OUT_DIR"

echo "Generating mTLS CA and leaf certificates in '$OUT_DIR'..."

# 1. Root CA (ECDSA P-256 — pure-Rust rustls-rustcrypto friendly & fast)
openssl ecparam -name prime256v1 -genkey -noout -out "$OUT_DIR/ca.key"
openssl req -x509 -new -key "$OUT_DIR/ca.key" -sha256 -days "$DAYS" \
  -subj "/CN=rustyled-local-ca" \
  -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign" \
  -out "$OUT_DIR/ca.crt"

# 2. Server cert (with SANs for loopback + RPi 5 hostname)
cat > "$OUT_DIR/server.ext" <<'EOF'
basicConstraints=CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=IP:127.0.0.1,DNS:localhost,DNS:rpi5-1
EOF

openssl ecparam -name prime256v1 -genkey -noout -out "$OUT_DIR/server.key"
openssl req -new -key "$OUT_DIR/server.key" -subj "/CN=rustyled-server" -out "$OUT_DIR/server.csr"
openssl x509 -req -in "$OUT_DIR/server.csr" \
  -CA "$OUT_DIR/ca.crt" -CAkey "$OUT_DIR/ca.key" -CAcreateserial \
  -days "$DAYS" -sha256 -extfile "$OUT_DIR/server.ext" \
  -out "$OUT_DIR/server.crt"

# 3. Client cert
cat > "$OUT_DIR/client.ext" <<'EOF'
basicConstraints=CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=clientAuth
EOF

openssl ecparam -name prime256v1 -genkey -noout -out "$OUT_DIR/client.key"
openssl req -new -key "$OUT_DIR/client.key" -subj "/CN=rustyled-client" -out "$OUT_DIR/client.csr"
openssl x509 -req -in "$OUT_DIR/client.csr" \
  -CA "$OUT_DIR/ca.crt" -CAkey "$OUT_DIR/ca.key" -CAcreateserial \
  -days "$DAYS" -sha256 -extfile "$OUT_DIR/client.ext" \
  -out "$OUT_DIR/client.crt"

# Clean up temporary CSR/ext/serial files
rm -f "$OUT_DIR/server.csr" "$OUT_DIR/client.csr" "$OUT_DIR/server.ext" "$OUT_DIR/client.ext" "$OUT_DIR/ca.srl"

chmod 600 "$OUT_DIR"/*.key
chmod 644 "$OUT_DIR"/*.crt

echo "Done! Generated:"
ls -la "$OUT_DIR"
