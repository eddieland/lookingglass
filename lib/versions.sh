#!/bin/sh
# Every pinned download. Bump a version together with its checksums: lib/tools.sh compares each tarball with the
# value here AND with the checksum file the project publishes, and refuses on either mismatch.
# shellcheck disable=SC2034  # the checksums are looked up by name in lib/tools.sh

# Caddy: https://github.com/caddyserver/caddy/releases. SHA-512, from caddy_<version>_checksums.txt.
LG_CADDY_VERSION=2.11.9
LG_CADDY_SHA512_mac_arm64="166a8fdd183dc597ebe3a12d71e2e8eb313ab673ae8d3e286cb92bb0078d0423\
3c23347543f7d7e8285b44136416e6718b0d106afe973de8ede4d81b6809c6bb"
LG_CADDY_SHA512_mac_amd64="c36155058098d916a2f3049be3ade6ccb0a1cb0cf3cb50ee8806ea67d5249e56\
7cf053024a5a4d2d50df5ec338c84c52aae1dfb147dfc62cabe1574a36d39282"
LG_CADDY_SHA512_linux_arm64="9e5e76d7888542924de2c25353ae87c5f77e2a22c5b1198633cae13688922282\
e05383d142599205c88d8d80eee5e967d291214d7abce4835329a191b20dd6e0"
LG_CADDY_SHA512_linux_amd64="0e85544340290a16ce4bfb76fe7d65e9de1bf3a6e67f5ccfff30b30d27ea4c73\
e078077b7bf3e58ae60b6b12e44327705287059c775bca5782e8ee85ea7edd75"

# Node: https://nodejs.org/dist/. SHA-256, from SHASUMS256.txt. .nvmrc carries the same version.
LG_NODE_VERSION=24.24.0
LG_NODE_SHA256_darwin_arm64=a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14
LG_NODE_SHA256_darwin_x64=584e8ea7a28ae61bd74d550c23883026b6febf7c0def35588a0ff62128875272
LG_NODE_SHA256_linux_arm64=b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8
LG_NODE_SHA256_linux_x64=dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937

# Quartz v4: pinned by commit, which is content-addressed; the tag is only how the clone finds it.
LG_QUARTZ_TAG=v4.5.2
LG_QUARTZ_SHA=4923affa7722dfc751f1074348e6dad214fe0c08

# lookingglass itself: https://github.com/eddieland/lookingglass/releases, one tarball per release target. SHA-256,
# from the release's SHA256SUMS, whose minisign signature the release workflow checked (design/release.md). The
# commit is the one the release names. scripts/release-pin.sh writes these four lines: after each release, the
# workflow's `pin` job pushes a branch with them for a pull request.
LG_RELEASE_BUILD=32
LG_RELEASE_COMMIT=489517282b3b06d2ed0c7ec5ab1a5f7aa9aeb5a3
LG_RELEASE_SHA256_aarch64_apple_darwin=a8e2fdb509548b0727486beba96127b2cdd3aafbc505b3c76c9c13c119225270
LG_RELEASE_SHA256_x86_64_unknown_linux_musl=e0ac7db210e3bcc5075ca3345bcfc371e6b8fadc52e690bdb3a967cfd0666b6f

# The feature builds are separate processes and read the pins from the environment.
export LG_CADDY_VERSION LG_NODE_VERSION LG_QUARTZ_TAG LG_QUARTZ_SHA
