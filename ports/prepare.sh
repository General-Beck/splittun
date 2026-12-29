#!/usr/bin/env bash
# Workspace-only Ubuntu root for linking and optional offline QEMU tests.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."
b=${PORTS_BUILD:-"$PWD/target/ports"}
case ${1:-} in
  arm64) suite=resolute; gcc=15; kernel=7.0.0-14-generic ;;
  riscv64) suite=noble; gcc=13; kernel=6.8.0-31-generic ;;
  *) echo "usage: bash ports/prepare.sh arm64|riscv64 [vm|check.deb]" >&2; exit 2 ;;
esac
a=$1
deb=
if [[ ${2:-} == *.deb ]]; then deb=$(realpath "$2"); fi
mkdir -p "$b/$a/root"
cd "$b/$a"
base=https://ports.ubuntu.com/ubuntu-ports
get() { curl -fsSL --max-time 600 --retry 3 "$1" -o "$2"; }
file="main/binary-$a/Packages.xz"
[[ -s ../$suite.sig ]] || get "$base/dists/$suite/InRelease" "../$suite.sig"
gpgv --keyring /usr/share/keyrings/ubuntu-archive-keyring.gpg "../$suite.sig"
grep -Fxq "Codename: $suite" "../$suite.sig"
sum=$(awk -v path="$file" 'length($1)==64 && $3==path{print $1}' "../$suite.sig")
[[ -s Packages.xz ]] || get "$base/dists/$suite/$file" Packages.xz
echo "$sum  Packages.xz" | sha256sum -c -
xz -dc Packages.xz >Packages
[[ -e root/lib ]] || ln -s usr/lib root/lib
fetch() {
    local f=${1##*/}
    if [[ ! -f $f ]] || ! echo "$2  $f" | sha256sum --quiet -c -; then
        get "$base/$1" "$f"
    fi
    echo "$2  $f" | sha256sum --quiet -c -
}
export -f get fetch
export base
packages() {
    awk -v names="$*" -v RS='' 'BEGIN{n=split(names,x," ");for(i=1;i<=n;i++)want[x[i]]=1}
       $2 in want {print;delete want[$2]} END{for (p in want){print "missing "p >"/dev/stderr";bad=1};exit bad}' Packages |
       awk '/^Filename:/{f=$2}/^SHA256:/{print f,$2}' >selected
    xargs -r -P6 -n2 bash -ec 'set -eo pipefail; fetch "$1" "$2"' _ <selected
    while read -r f hash; do
        f=${f##*/}
        case $f in linux-*) dest=kernel ;; *) dest=root ;; esac
        dpkg-deb -x "$f" "$dest"
    done <selected
}
if [[ -z ${2:-} ]]; then
    packages libc6 libc6-dev libgcc-s1 "libgcc-$gcc-dev"
    exit
fi
# Local APT reads just the verified release index and an empty dpkg database.
mkdir -p apt/{lists/partial,archives/partial,empty}
touch apt/status
printf 'deb [trusted=yes arch=%s] file:%s ./\n' "$a" "$PWD" >apt/list.list
opts=(-o "APT::Architecture=$a" -o "APT::Architectures=$a"
  -o "Dir::Etc::sourcelist=$PWD/apt/list.list" -o Dir::Etc::sourceparts=-
  -o "Dir::State=$PWD/apt" -o "Dir::State::status=$PWD/apt/status"
  -o "Dir::Cache=$PWD/apt" -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache=
  -o "Dir::Log=$PWD/apt" -o Debug::NoLocking=1 -o Acquire::Languages=none)
export APT_CONFIG=$PWD/apt/isolated.conf
printf 'Dir::Etc::Parts "%s/apt/empty"; Dir::Etc::main "-";\n' "$PWD" >"$APT_CONFIG"
apt-get "${opts[@]}" update -qq
if [[ -n $deb ]]; then
    apt-get "${opts[@]}" --no-install-recommends -s install "$deb" >apt/simulation
    grep -E '^(Inst|Conf) splittun(-cli)? ' apt/simulation
    exit
fi
[[ $2 == vm ]]
apt-get "${opts[@]}" -s --no-install-recommends install bash curl dpkg tar systemd iproute2 nftables passwd kmod coreutils libc-bin wireguard-tools busybox-static >apt/guest
mapfile -t libs < <(awk '/^Inst lib/{split($2,a,":");print a[1]}' apt/guest)
extra=()
if [[ $a == arm64 ]]; then extra+=(rust-coreutils coreutils-from-uutils); fi
packages "${libs[@]}" "${extra[@]}" zlib1g bash curl dpkg tar systemd iproute2 nftables passwd kmod coreutils wireguard-tools busybox-static "linux-image-$kernel" "linux-modules-$kernel"
