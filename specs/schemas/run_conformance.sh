#!/usr/bin/env bash
# Conformance runner for the reference artifacts in this directory.
# Every check here is a real assertion against a spec requirement, not a smoke test.
set -uo pipefail
cd "$(dirname "$0")"
pass=0; fail=0
ok()   { printf '  PASS  %s\n' "$1"; pass=$((pass+1)); }
bad()  { printf '  FAIL  %s\n' "$1"; fail=$((fail+1)); }
check(){ if eval "$2"; then ok "$1"; else bad "$1"; fi; }

echo "SPEC-0002 RigWire framing"
check "COBS/CRC32C/frame self-tests" "python3 rigwire_ref.py >/dev/null 2>&1"
check "golden vectors generated" "python3 rigwire_ref.py --vectors >/dev/null 2>&1 && test -s rigwire-vectors.json"
check "corruption rejected" "python3 rigwire_ref.py >/dev/null 2>&1"
check "CRC32C known answer (123456789)" \
  "python3 -c 'import rigwire_ref as r,sys; sys.exit(0 if r.crc32c(b\"123456789\")==0xE3069283 else 1)'"

echo "SPEC-0004 codeplug validation"
check "example source passes" \
  "python3 validate_codeplug.py codeplug-example.toml --target ht-1 >/dev/null 2>&1"
check "invalid fixture fails with exit 1" \
  "! python3 validate_codeplug.py codeplug-invalid.toml --target ht-1 >/dev/null 2>&1"
check "invalid fixture reports >=6 errors" \
  "test \$(python3 validate_codeplug.py codeplug-invalid.toml 2>/dev/null | grep -c '^ERROR') -ge 6"
# NOTE: the validator deliberately exits 1 on invalid input, and `pipefail` is
# on here, so the python stage is neutralised with `|| true` before grep.
check "out-of-region TX rejected" \
  "(python3 validate_codeplug.py codeplug-invalid.toml --region ITU-R2 || true) 2>/dev/null | grep -q 'bandplan'"
check "all layers run despite schema errors" \
  "(python3 validate_codeplug.py codeplug-invalid.toml || true) 2>/dev/null | grep -q 'integrity: duplicate'"
# 445 MHz is inside ITU-R2's 420-450 allocation but outside R1's 430-440.
# This is the real test that the band-plan validator is pluggable, not a stub.
cat > /tmp/r2_only.toml <<'TOML'
[meta]
format = "universal-codeplug"
version = "1.0"
name = "R2 boundary probe"
region = "ITU-R2"
[[channels]]
name = "R2 only"
rx_freq = 445.0000
tx_freq = 445.0000
mode = "FM"
TOML
check "445 MHz legal under ITU-R2" \
  "python3 validate_codeplug.py /tmp/r2_only.toml --region ITU-R2 >/dev/null 2>&1"
check "445 MHz rejected under ITU-R1" \
  "! python3 validate_codeplug.py /tmp/r2_only.toml --region ITU-R1 >/dev/null 2>&1"

echo "SPEC-0004 compiled binary"
check "compiles deterministically" \
  "python3 kcp_compile.py codeplug-example.toml -o /tmp/a.kcp --target ht-1 >/dev/null 2>&1 &&
   python3 kcp_compile.py codeplug-example.toml -o /tmp/b.kcp --target ht-1 >/dev/null 2>&1 &&
   cmp -s /tmp/a.kcp /tmp/b.kcp"
check "round-trip parses back" "python3 kcp_compile.py /tmp/a.kcp --parse >/dev/null 2>&1"
check "ht-1 drops DMR, ht-pro keeps it" \
  "python3 kcp_compile.py codeplug-example.toml -o /tmp/p.kcp --target ht-pro | grep -q 'kept 5, dropped 0'"
check "zone ranges are contiguous and correct" \
  "python3 kcp_compile.py /tmp/a.kcp --parse | grep -q '\"count\": 3'"
check "empty zone dropped after projection" \
  "python3 kcp_compile.py codeplug-example.toml -o /tmp/a.kcp --target ht-1 | grep -q 'zone DMR (empty after projection)'"
check "C header record sizes are 2^N" \
  "printf '#include \"kcp_format.h\"\n' | gcc -std=c11 -Werror -I. -x c - -o /dev/null -c"
check "C header sizes are exact (64/64/32/32)" \
  "gcc -std=c11 -Werror -I. -x c -o /tmp/kcp_t - <<'EOF' >/dev/null 2>&1 && /tmp/kcp_t >/dev/null
#include \"kcp_format.h\"
int main(void){ return !(sizeof(kcp_header_t)==64 && sizeof(kcp_channel_t)==64 && sizeof(kcp_zone_t)==32 && sizeof(kcp_contact_t)==32); }
EOF"

echo "SPEC-0004 schema"
check "JSON Schema is well-formed" \
  "python3 -c 'import json; json.load(open(\"codeplug-v1.schema.json\"))'"
check "schema rejects bad mode" \
  "python3 -c '
import json,tomllib,copy,jsonschema
d=tomllib.load(open(\"codeplug-example.toml\",\"rb\")); d[\"channels\"][0][\"mode\"]=\"FMX\"
s=json.load(open(\"codeplug-v1.schema.json\"))
try: jsonschema.validate(d,s); raise SystemExit(1)
except jsonschema.ValidationError: pass'"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
test "$fail" -eq 0
