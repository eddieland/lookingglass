#!/bin/sh
# Every pinned download. Bump a version together with its checksums: lib/tools.sh compares each tarball with the
# value here AND with the checksum file the project publishes, and refuses on either mismatch.
# shellcheck disable=SC2034  # the checksums are looked up by name in lib/tools.sh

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
LG_RELEASE_BUILD=65
LG_RELEASE_COMMIT=ea8760d215d0cafbede32d26f3715c13926e719d
LG_RELEASE_SHA256_aarch64_apple_darwin=d896033d2e987942ce609e49a3db4e2785e32a939c2ee38fc8ac07512d0bf03a
LG_RELEASE_SHA256_x86_64_unknown_linux_musl=790b5941291cd79ecd2dbacdf9c226f6842e49211da1c192964245a1e1ae1146

# The feature builds are separate processes and read the pins from the environment.
export LG_NODE_VERSION LG_QUARTZ_TAG LG_QUARTZ_SHA
