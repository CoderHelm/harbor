#!/usr/bin/env bash
# Signs a file the way the release workflow does, with an authority made for a test.
#   sign.sh <folder with authority.pem, or empty> <file> <workflow> <who told> [what the certificate may do]
# Leaves <file>.sigstore.json, and authority.pem with authority.pub when they were not there.
set -euo pipefail
dir=$1 file=$2 workflow=$3 told=$4
uses=${5:-$'keyUsage=critical,digitalSignature\nextendedKeyUsage=codeSigning'}
cd "$dir"
if [ ! -f authority.pem ]; then
  openssl ecparam -name secp384r1 -genkey -noout -out authority.key
  openssl req -x509 -new -key authority.key -sha384 -subj "/O=test/CN=authority" -days 2 -out authority.pem
  openssl x509 -in authority.pem -noout -pubkey > authority.pub
fi
openssl ecparam -name prime256v1 -genkey -noout -out leaf.key
openssl req -new -key leaf.key -subj "/CN=x" -out leaf.csr
printf '%s\nsubjectAltName=critical,URI:%s\n1.3.6.1.4.1.57264.1.8=ASN1:UTF8String:%s\n' "$uses" "$workflow" "$told" > leaf.ext
openssl x509 -req -in leaf.csr -CA authority.pem -CAkey authority.key -set_serial 7 -days 1 -sha384 -extfile leaf.ext -outform der -out leaf.der 2> /dev/null
printf '{"verificationMaterial":{"certificate":{"rawBytes":"%s"}},"messageSignature":{"signature":"%s"}}' \
  "$(openssl base64 -A -in leaf.der)" "$(openssl dgst -sha256 -sign leaf.key "$file" | openssl base64 -A)" > "$file.sigstore.json"
