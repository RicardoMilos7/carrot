#!/usr/bin/env bash
# Install the pinned LLVM family for the native Ubuntu ARM CI job. Limit apt
# to the distro and LLVM repositories for this invocation; unrelated runner
# image feeds must not be required to build the compiler.
set -euo pipefail

if [[ $(uname -s) != Linux || $(dpkg --print-architecture) != arm64 ]]; then
    echo "Expected a native Linux ARM64 runner" >&2
    exit 1
fi
# shellcheck source=/dev/null
source /etc/os-release
if [[ ${ID:-} != ubuntu || ${VERSION_CODENAME:-} != noble ]]; then
    echo "Expected Ubuntu 24.04 (noble)" >&2
    exit 1
fi

retry=$(dirname "$0")/retry.sh
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
# apt's unprivileged downloader must be able to read the scoped key and lists.
chmod 0755 "$work"
mkdir -m 0700 "$work/gnupg"
mkdir "$work/lists"
bash "$retry" curl --fail --silent --show-error --location \
    --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 60 \
    --output "$work/llvm.asc" https://apt.llvm.org/llvm-snapshot.gpg.key
chmod 0644 "$work/llvm.asc"

# Pin the complete primary-key fingerprint, and reject a response containing
# any additional primary key. This key is trusted only for the LLVM source.
key=$(gpg --no-options --batch --homedir "$work/gnupg" --with-colons --show-keys "$work/llvm.asc")
fingerprint=$(awk -F: '$1=="pub" {primary=1} $1=="fpr" && primary {print $10; primary=0}' <<< "$key")
if [[ $fingerprint != 6084F3CF814B57C1CF12EFD515CF4D18AF4F7421 ]]; then
    echo "Unexpected LLVM archive signing key" >&2
    exit 1
fi

cat > "$work/ci.sources" << SOURCES
Types: deb
URIs: https://ports.ubuntu.com/ubuntu-ports/
Suites: noble noble-updates noble-security
Components: main universe
Architectures: arm64
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: https://apt.llvm.org/noble/
Suites: llvm-toolchain-noble-23
Components: main
Architectures: arm64
Signed-By: $work/llvm.asc
SOURCES
chmod 0644 "$work/ci.sources"

apt_options=(
    -o "Dir::Etc::sourcelist=$work/ci.sources"
    -o Dir::Etc::sourceparts=-
    -o "Dir::State::lists=$work/lists"
    -o Acquire::Retries=3
    -o APT::Update::Error-Mode=any
)
# A disposable apt list tree may contain runner-root-owned partial files,
# so remove it with the same privilege used for the package installation.
trap 'sudo rm -rf -- "$work/lists"; rm -rf -- "$work"' EXIT
bash "$retry" sudo apt-get "${apt_options[@]}" update
bash "$retry" sudo apt-get "${apt_options[@]}" install -y --no-install-recommends \
    llvm-23-dev libpolly-23-dev libzstd-dev zlib1g-dev

llvm_version=$(/usr/lib/llvm-23/bin/llvm-config --version)
if [[ $llvm_version != 23.1.* ]]; then
    echo "Expected LLVM 23.1.x, found $llvm_version" >&2
    exit 1
fi
