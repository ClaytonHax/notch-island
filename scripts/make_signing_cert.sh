#!/bin/bash
# Creates a local self-signed code-signing identity ("Dynamic Island Dev") in your login keychain,
# so macOS keeps Screen Recording / Accessibility permissions across rebuilds.
# macOS asks for your password once (to trust the certificate for code signing).
set -e
NAME="Dynamic Island Dev"
if security find-identity -v -p codesigning | grep -q "$NAME"; then echo "Already set up: $NAME"; exit 0; fi
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; cd "$D"
cat > c.cnf <<CNF
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=$NAME
[ext]
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
basicConstraints=critical,CA:false
CNF
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -keyout key.pem -out cert.pem -days 3650 -config c.cnf 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey key.pem -in cert.pem -out id.p12 -passout pass:tmp -name "$NAME" 2>/dev/null
security import id.p12 -k ~/Library/Keychains/login.keychain-db -P tmp -T /usr/bin/codesign
security add-trusted-cert -r trustRoot -p codeSign -k ~/Library/Keychains/login.keychain-db cert.pem
echo "Done: builds will now be signed with \"$NAME\"."
