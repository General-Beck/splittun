# Sourced from build.sh after ELF and unit checks.
umask 022
version=$(dpkg-parsechangelog -SVersion)
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(dpkg-parsechangelog -STimestamp)}
base=${package}_${version}_${arch}.deb
ubuntu=26.04
[[ $arch != riscv64 ]] || ubuntu=24.04
mkdir -p "$out"
work=$(mktemp -d "$d/pkg.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
root=$work/pkg
doc=$root/usr/share/doc/$package
bin=$root/usr/bin/splittun
mkdir -p "$root/DEBIAN" "$doc/examples"
install -Dm755 "$binary" "$bin"
install -Dm755 debian/splittun-setup "$root/usr/sbin/splittun-setup"
for script in postinst prerm postrm; do
    sh -n "debian/$script"
    install -m755 "debian/$script" "$root/DEBIAN/"
done
bash -n debian/splittun-setup
for file in systemd/splittun.service systemd/splittun.socket desktop/splittun.desktop; do
    if [[ $variant == cli && $file == desktop/* ]]; then continue; fi
    if [[ $file == desktop/* ]]; then dest=$root/usr/share/applications; else dest=$root/usr/lib/systemd/system; fi
    install -Dm644 "$file" "$dest/${file##*/}"
    sed -i 's|/usr/local/bin/splittun|/usr/bin/splittun|g' "$dest/${file##*/}"
done
if [[ $variant == desktop ]]; then
    desktop-file-validate "$root/usr/share/applications/splittun.desktop"
    install -Dm644 desktop/splittun.svg "$root/usr/share/icons/hicolor/scalable/apps/splittun.svg"
fi
install -m644 examples/rules.json "$doc/examples/"
install -m644 debian/README.Debian LICENSE NOTICE.md "$doc/"
install -m644 ports/INSTALL.md ports/INSTALL.ru.md "$doc/"
install -d "$doc/docs"
install -m644 docs/vpn.md docs/vpn.ru.md "$doc/docs/"
gzip -9n <README.ru.md >"$doc/README.ru.md.gz"
gzip -9n <README.md >"$doc/README.md.gz"
gzip -9n <debian/changelog >"$doc/changelog.Debian.gz"
# Keep Rust dependency notices with the binary. Never package local state,
# build caches, personal profiles, environment files or test output.
{
    printf 'SplitTun %s (%s)\n' "$version" "$package"
    cat NOTICE.md LICENSE
    printf '\nThird-party Rust libraries and bundled notices:\n'
    cargo metadata "${features[@]}" --locked --offline --format-version 1 --filter-platform "$target" |
        jq -r '.packages | sort_by(.name,.version)[] | select(.source!=null) | [.name,.version,.license,.manifest_path] | @tsv' |
        while IFS=$'\t' read -r name ver license manifest; do
            printf '\n==== %s %s (%s) ====\n' "$name" "$ver" "$license"
            find "${manifest%/*}" -maxdepth 1 -type f \( -iname 'licen?e*' -o -iname 'copying*' -o -iname 'unlicense*' -o -iname 'notice*' \) -print0 |
                sort -z | while IFS= read -r -d '' notice; do
                    printf '\n%s\n' "${notice##*/}"
                    cat "$notice"
                done
        done
} >"$doc/copyright"
if [[ $arch == amd64 ]]; then
    dpkg-shlibdeps -O "$bin" >"$work/substvars"
else
    printf 'shlibs:Depends=libc6 (>= 2.39), libgcc-s1 (>= 12)\n' >"$work/substvars"
fi
DEB_HOST_ARCH=$arch dpkg-gencontrol -p"$package" -P"$root" -T"$work/substvars" -f"$work/files" -n"$base"
(cd "$root"; find usr -type f -print0 | sort -z | xargs -0 md5sum >DEBIAN/md5sums)
find "$root" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
dpkg-deb --root-owner-group --build -Zxz -z6 "$root" "$work/$base"
[[ $(dpkg-deb -f "$work/$base" Architecture) == "$arch" ]]
dpkg-deb -R "$work/$base" "$work/check"
(cd "$work/check"; md5sum --check --quiet DEBIAN/md5sums)
cmp "$binary" "$work/check/usr/bin/splittun"
upstream=${version%-*}
[[ $("${runner[@]}" "$work/check/usr/bin/splittun" --version) == "splittun ${upstream//\~/-}" ]]
[[ $(dpkg-deb -f "$work/$base" Package) == "$package" ]]
if [[ $variant == cli ]]; then
    [[ ! -e $root/usr/share/applications && ! -e $root/usr/share/icons ]]
    [[ -z $(dpkg-deb -f "$work/$base" Recommends) ]]
    if "${runner[@]}" "$bin" tray --help >/dev/null 2>&1; then exit 1; fi
fi
if [[ $arch != amd64 ]]; then
    printf '#!/bin/bash\nexec %q -L %q %q "$@"\n' "${runner[0]}" "$sys" "$work/check/usr/bin/splittun" >"$work/run"
    chmod +x "$work/run"
    bash ports/profiles.sh "$work/run"
fi
install -m644 "$work/$base" "$out/$base"
tar --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner -czf "$out/$package-$version-ubuntu-$ubuntu-$arch.tar.gz" -C "$root/usr/bin" splittun -C "$doc" INSTALL.md INSTALL.ru.md docs LICENSE NOTICE.md copyright
(cd "$out"; sha256sum "$base" >"$base.sha256"; sha256sum -c "$base.sha256")
source ports/provenance.sh
